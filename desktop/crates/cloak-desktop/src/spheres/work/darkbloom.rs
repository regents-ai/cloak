//! `Work -> Darkbloom` state, `0600` local settings, loopback `cloak_darkbloom_*` MCP probing &
//! controls, `MemoryGovernor` lease evaluator, Monitor vs. Controls 4-tab Apple Silicon UI, honest
//! non-host UX, and dev `/break-ui` preview seeds.

use super::pick;
use super::schema::{WorkItemRow, WorkTabId};
use super::shell::app_shell::{
    WorkAsyncSlot, WorkPosture, action_banner, arr, jb, jf, js, ju, obj, session_links_allowed,
    text_or, vb, vs, vu,
};
use super::state::{Cx, WorkWorkbenchView};
use crate::router::cloud_settings_anchor;
use crate::state::{AppSession, CloakSphere};
use chrono::Timelike as _;
use cloak_core::app_platform::{DomainMcpCallContext, read_bounded_json};
use cloak_core::darkbloom_host::{
    HostPowerThermal, ensure_darkbloom_daemon_blocking, install_verified_darkbloom,
    sample_host_power_thermal,
};
use cloak_core::darkbloom_mcp::{
    LoopbackHttpLimits, dispatch_darkbloom_mcp_tool, dispatch_darkbloom_mcp_tool_with_action_check,
    loopback_http_request_checked, map_darkbloom_http_error,
};
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{reject_symlink_path, write_owner_only_atomically};
use cloak_desktop_service::ServiceSnapshot;
use cloak_platform::PlatformCapabilities;
use cloak_ui_kit::{
    BrandLogo, BreakUiMode, Btn as B, NoticeTone as T, action_group, banner, brand_logo, btn,
    btn_pair, choice_strip, col, end_truncate, format_bytes, format_usd_micros, grouped_rows,
    header_bar, human_plural, kv_group, kv_sub, metrics_rows, middle_truncate, progress_bar,
    quiet_value, row_sub, row_wrap, section_kv, section_sub, status_pill, switch_row, wrap_bar,
};
#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
use cloak_ui_kit::{WORST_CJK_RTL, WORST_NAME};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use uuid::Uuid;

const EARN_REQUIRES_CLOUD: &str = "Earn mode requires Cloud allowed with Offline Session off.";
const SWITCH_LOCKED: &str = "Unlock Cloak before switching models.";
const SAVE_LOCKED: &str = "Unlock Cloak before saving Darkbloom settings.";

const DOCS_URL: &str = "https://darkbloom.dev";
const CONSOLE_URL: &str = "https://console.darkbloom.dev/";
const SETTINGS_FILE: &str = "darkbloom_ui_settings.json";
const MAX_LOOPBACK_HTTP_BYTES: usize = 2 * 1024 * 1024;
const LOOPBACK_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const LOOPBACK_IO_TIMEOUT: Duration = Duration::from_secs(5);
const UNSUPPORTED_APPLY_MSG: &str = concat!(
    "Saved to Cloak locally; your installed Darkbloom daemon ",
    "does not support remote settings apply"
);
const DAYS: &[&str] = &["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const SECS: &[&str] = &[
    concat!(
        "darkbloom-serve-controls|Serving Mode & Instant Handoff|",
        "Controls Darkbloom serving state over 127.0.0.1 and local server discovery in Cloak."
    ),
    "darkbloom-serve-monitor|Live Monitor (Read-Only Telemetry)|Observed from MemoryGovernor and loopback 127.0.0.1.",
    "darkbloom-setup-group|Setup & Remediation Guide|",
    "darkbloom-networks-group|Serving Networks|Read-only catalog.",
    "darkbloom-models-autopilot|Controls · Model Autopilot|Enroll, Resume, and Sync Pool require Cloud allowed.",
    "darkbloom-local-api|Local Loopback API & Token Boundary|Raw bearer tokens are never read into UI state.",
    "darkbloom-cooling-group|Live Monitor · Cooling & Thermal Telemetry|",
    concat!(
        "darkbloom-hw-schedule-group|Controls · Darkbloom Schedule & Settings|",
        "Revision-checked daemon sync (provider.toml) + local 0600 merge."
    ),
    concat!(
        "darkbloom-limits-qos|Resource Limits & Active QoS Pauses|",
        "Cloak enforces Battery, Thermal, Quiet Hours, and Foreground Preemption pauses ",
        "by sending pause/stop to Darkbloom; RAM and compute caps stay Cloak planning limits."
    ),
];
fn split3(s: &'static str) -> (&'static str, &'static str, &'static str) {
    let mut fields = s.split('|');
    let mut next = || fields.next().unwrap_or_default();
    (next(), next(), next())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DarkbloomServingMode {
    #[default]
    Off,
    Local,
    Earn,
}
impl DarkbloomServingMode {
    const ALL: &'static [Self] = &[Self::Off, Self::Local, Self::Earn];
    const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Local => "Local",
            Self::Earn => "Earn",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApOp {
    Pause,
    Resume,
    Sync,
    Disable,
    Pin(String),
    Unpin(String),
}
impl ApOp {
    fn wire(&self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Pause => ("pause", "Pause", "ap-pause-resume"),
            Self::Resume => ("resume", "Resume", "ap-pause-resume"),
            Self::Sync => ("sync", "Sync Pool", "ap-sync"),
            Self::Disable => ("disable", "Disable", "ap-disable"),
            Self::Pin(_) => ("pin", "Pin", "ap-pin"),
            Self::Unpin(_) => ("unpin", "Unpin", "ap-unpin"),
        }
    }
    fn needs_net(&self, dl: bool) -> bool {
        let net = matches!(self, Self::Resume | Self::Sync);
        net || (matches!(self, Self::Pin(_)) && !dl)
    }
}

// A switch always displays and updates the same field.
struct DbSwitch {
    copy: &'static str,
    detail: fn(&DarkbloomUiSettings, &'static str) -> String,
    get: fn(&DarkbloomUiSettings) -> bool,
    set: fn(&mut DarkbloomUiSettings, bool),
}

macro_rules! db_switches {
    ($($name:ident: $field:ident => $copy:literal $(, $detail:expr)?;)+) => {
        $(const $name: DbSwitch = DbSwitch {
            copy: $copy,
            detail: db_switches!(@detail $($detail)?),
            get: |settings| settings.$field,
            set: |settings, enabled| settings.$field = enabled,
        };)+
    };
    (@detail $detail:expr) => { $detail };
    (@detail) => { |_, text| text.to_owned() };
}

db_switches! {
    HANDOFF: darkbloom_local_handoff =>
        "darkbloom-instant-handoff-switch|Instant Handoff|\
         Includes Darkbloom's 127.0.0.1 server in Local -> Models server discovery when saved.";
    SCHEDULE: schedule_enabled =>
        "darkbloom-hw-schedule-toggle|Native Serving Schedule|Restrict serving by weekday and hour window.";
    IDLE_UNLOAD: idle_unload_enabled =>
        "darkbloom-hw-idle-unload-toggle|Idle Model Unload|",
        |settings, _| format!("Auto-unload idle models ({}).", settings.unload_label());
    AUTO_UPDATE: auto_update =>
        "darkbloom-hw-auto-update-toggle|Automatic Darkbloom Updates|Keep Apple-signed runtime updated when Cloud allowed.";
    PRELOAD: startup_preload =>
        "darkbloom-hw-startup-preload-toggle|Preload Model at Startup|Warm selected model into memory at startup.";
    IN_USE: in_use_serve =>
        "darkbloom-hw-in-use-toggle|Serve While In Use|Planning preference for when you use this Mac.";
    PAUSE_BATTERY: pause_on_battery =>
        "darkbloom-hw-pause-battery|Auto-Pause on Battery|Pauses Darkbloom automatically on battery power or Low Power Mode.";
    PAUSE_THERMAL: pause_on_high_thermal =>
        "darkbloom-hw-pause-thermal|Auto-Pause When Running Hot|\
         Pauses Darkbloom automatically when macOS thermal state reaches serious/critical.";
    QUIET_HOURS: quiet_hours_enabled =>
        "darkbloom-hw-quiet-hours|Auto-Pause Quiet Hours|", |settings, _| {
            let start = fmt_h(settings.quiet_start_hour);
            let end = fmt_h(settings.quiet_end_hour);
            format!("Automatically pauses Darkbloom from {start} to {end}.")
        };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DarkbloomConfirm {
    EarnMode,
    SwitchModel { id: String, name: String },
    RemoveModel { id: String, name: String },
    InstallVerified,
    ExternalUrl(&'static str),
    DynamicExternalUrl(String),
}

#[derive(Clone)]
enum C {
    Refresh(u8, bool),
    Tab(u8, u8),
    Settings(u8),
    LocalModels(u8),
    Funds,
    WorkTab(WorkTabId),
    Mode(DarkbloomServingMode),
    Confirm(u8),
    Cancel,
    Ap(ApOp),
    Pin(usize, String, bool),
    Validate(usize, String, bool),
    Switch(usize, String, String),
    DownloadModel(usize, String),
    RemoveModel(usize, String, String),
    CancelOp(usize, String),
    InstallVerified(u8),
    EnsureDaemon(u8),
    LinkAccount(u8),
    AccountSignIn(u8),
    EnableAutopilot,
    OpenDynamicUrl(u8, String),
    Docs(bool),
    Console,
    Copy(u8, String),
    Day(&'static str),
    Hour(bool, bool, u8),
    Ram(bool, Option<i16>),
    Reset,
    DiscardDraft(u8),
    SaveToDaemon(u8, bool),
    SaveLocalOnly,
}
const REFRESH_IDS: [&str; 10] = [
    "refresh-btn",
    "setup-check-again",
    "activity-refresh",
    "hw-refresh",
    "action-guide-cta",
    "conflict-refresh",
    "ap-enable",
    "open-hw-2",
    "open-hw-3",
    "open-local-2",
];
const CONFIRM_META: [(&str, &str); 6] = [
    ("serving-confirm-apply", "Confirm Earn Mode"),
    ("switch-confirm-apply", "Confirm Switch"),
    ("ext-open", "Confirm Open"),
    ("remove-confirm-apply", "Confirm Remove"),
    ("install-confirm-apply", "Confirm Verified Install"),
    ("dyn-ext-open", "Confirm Open"),
];
const COPY_META: [(&str, &str); 3] = [
    ("ext-copy", "Copy URL"),
    ("nonhost-copy-docs", "Copy Link"),
    ("copy-endpoint", "Copy Address"),
];
const DISCARD_META: [(&str, &str); 3] = [
    ("draft-discard", "Discard"),
    ("hw-draft-discard", "Discard"),
    ("conflict-discard", "Reload Daemon Settings"),
];

impl C {
    fn id_lbl(&self) -> (String, String) {
        let refresh = "Refresh Local Service";
        let named = |id: String, label: &str| (id, label.to_owned());
        let (id, label) = match self {
            Self::Refresh(tag, flag) => {
                let id = REFRESH_IDS
                    .get(*tag as usize)
                    .copied()
                    .unwrap_or("hw-refresh");
                let lbl = match tag {
                    0 => pick(*flag, "Checking…", refresh),
                    1 | 2 => "Check Again",
                    4 => pick(*flag, refresh, "Check Again"),
                    _ => refresh,
                };
                (id, lbl)
            }
            Self::Tab(0, tab) => {
                return named(
                    format!("jump-tab-{tab}"),
                    pick(*tab == 1, "Models", "Hardware"),
                );
            }
            Self::Tab(1, _) => ("serve-edit-hw", "Edit in Hardware"),
            Self::Tab(4, tab) => {
                let lbl = match tab {
                    1 => "Open Models",
                    2 => "Open Activity",
                    _ => "Open Hardware",
                };
                ("action-guide-cta", lbl)
            }
            Self::Tab(index, _) => return named(format!("open-hw-{index}"), "Open Hardware"),
            Self::Settings(index) => {
                return named(format!("open-settings-{index}"), "Open Settings");
            }
            Self::LocalModels(index) => {
                return named(format!("open-local-{index}"), "Open Local → Models");
            }
            Self::Funds => ("nonhost-open-private-funds", "Open Private Funds"),
            Self::WorkTab(WorkTabId::Antseed) => ("open-antseed", "Open Antseed"),
            Self::WorkTab(_) => ("nonhost-open-taskmarket", "Open Taskmarket"),
            Self::Mode(mode) => {
                let label = mode.label();
                return named(
                    format!("serving-mode-{}", label.to_ascii_lowercase()),
                    label,
                );
            }
            Self::Confirm(ix) => CONFIRM_META[(*ix as usize).min(5)],
            Self::Cancel => ("confirm-cancel", "Cancel"),
            Self::Ap(op) => {
                let (_, label, id) = op.wire();
                (id, label)
            }
            Self::Pin(index, _, pinned) => {
                return named(format!("ap-pin-{index}"), pick(*pinned, "Unpin", "Pin"));
            }
            Self::Validate(index, _, busy) => {
                return named(
                    format!("validate-model-{index}"),
                    pick(*busy, "Validating…", "Validate (Dry-Run)"),
                );
            }
            Self::Switch(index, _, _) => {
                return named(format!("switch-model-{index}"), "Switch Model");
            }
            Self::DownloadModel(index, _) => {
                return named(format!("download-model-{index}"), "Download");
            }
            Self::RemoveModel(index, _, _) => {
                return named(format!("remove-model-{index}"), "Remove");
            }
            Self::CancelOp(index, _) => {
                return named(format!("cancel-op-{index}"), "Cancel");
            }
            Self::InstallVerified(tag) => {
                return named(
                    format!("install-verified-{tag}"),
                    "Install Verified Darkbloom",
                );
            }
            Self::EnsureDaemon(tag) => {
                return named(format!("ensure-daemon-{tag}"), "Start & Connect Darkbloom");
            }
            Self::LinkAccount(tag) => {
                return named(format!("link-account-{tag}"), "Link Account");
            }
            Self::AccountSignIn(tag) => {
                return named(format!("account-signin-{tag}"), "Sign In to Dashboard");
            }
            Self::EnableAutopilot => ("ap-enable-live", "Enable Autopilot"),
            Self::OpenDynamicUrl(tag, _) => {
                return named(format!("open-verify-url-{tag}"), "Open Verification Page");
            }
            Self::Docs(nonhost) => pick(
                *nonhost,
                ("nonhost-docs-link", "Learn about Darkbloom"),
                ("setup-docs", "Open darkbloom.dev"),
            ),
            Self::Console => ("console-link", "Dashboard & Payouts"),
            Self::Copy(ix, _) => COPY_META[(*ix as usize).min(2)],
            Self::Day(day) => {
                let mut chars = day.chars();
                let label = chars.next().map_or_else(String::new, |first| {
                    format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
                });
                return (format!("day-{day}"), label);
            }
            Self::Hour(quiet, start, delta) => {
                let (group, edge) = (pick(*quiet, "quiet", "sched"), pick(*start, "start", "end"));
                let (step, label) = pick(*delta == 1, ("inc", "+1h"), ("dec", "-1h"));
                return named(format!("hw-{group}-{edge}-{step}"), label);
            }
            Self::Ram(in_use, delta) => {
                let group = pick(*in_use, "inuse", "idle");
                let Some(value) = delta else {
                    return named(format!("hw-{group}-ram-auto"), "Auto");
                };
                return (
                    format!("hw-{group}-ram-{}", pick(*value < 0, "dec", "inc")),
                    format!("{value:+} GB"),
                );
            }
            Self::Reset => ("hw-reset-defaults", "Reset Defaults"),
            Self::DiscardDraft(ix) => DISCARD_META[(*ix as usize).min(2)],
            Self::SaveToDaemon(tag, busy) => (
                pick(*tag == 0, "draft-save-daemon", "hw-save-daemon"),
                pick(*busy, "Saving…", "Save Settings"),
            ),
            Self::SaveLocalOnly => ("draft-save-local", "Save Locally"),
        };
        (id.into(), label.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct DarkbloomUiSettings {
    pub serving_mode: DarkbloomServingMode,
    pub darkbloom_local_handoff: bool,
    pub schedule_enabled: bool,
    pub schedule_days: Vec<String>,
    pub schedule_start_hour: u8,
    pub schedule_end_hour: u8,
    pub idle_unload_enabled: bool,
    pub idle_unload_minutes: u16,
    pub auto_update: bool,
    pub startup_preload: bool,
    pub idle_max_ram_gb: u16,
    pub in_use_serve: bool,
    pub in_use_max_ram_gb: u16,
    pub idle_after_minutes: u16,
    pub idle_compute_pct: u8,
    pub pause_on_battery: bool,
    pub pause_on_high_thermal: bool,
    pub quiet_hours_enabled: bool,
    pub quiet_start_hour: u8,
    pub quiet_end_hour: u8,
}
impl Default for DarkbloomUiSettings {
    fn default() -> Self {
        Self {
            serving_mode: DarkbloomServingMode::Off,
            darkbloom_local_handoff: false,
            schedule_enabled: false,
            schedule_days: DAYS[..5].iter().map(|&d| d.into()).collect(),
            schedule_start_hour: 22,
            schedule_end_hour: 7,
            idle_unload_enabled: true,
            idle_unload_minutes: 60,
            auto_update: true,
            startup_preload: true,
            idle_max_ram_gb: 0,
            in_use_serve: false,
            in_use_max_ram_gb: 8,
            idle_after_minutes: 2,
            idle_compute_pct: 100,
            pause_on_battery: true,
            pause_on_high_thermal: true,
            quiet_hours_enabled: false,
            quiet_start_hour: 22,
            quiet_end_hour: 7,
        }
    }
}
fn ordered_days(days: &[String]) -> Vec<String> {
    DAYS.iter()
        .filter(|&&id| days.iter().any(|d| d.eq_ignore_ascii_case(id)))
        .map(|&id| id.to_owned())
        .collect()
}

impl DarkbloomUiSettings {
    pub fn sanitized(mut self, max_cap_gb: u16) -> Self {
        let cap = max_cap_gb.clamp(4, 512);
        let ds = ordered_days(&self.schedule_days);
        self.schedule_days = if ds.is_empty() {
            Self::default().schedule_days
        } else {
            ds
        };
        self.schedule_start_hour %= 24;
        self.schedule_end_hour %= 24;
        self.quiet_start_hour %= 24;
        self.quiet_end_hour %= 24;
        self.idle_unload_minutes = match (self.idle_unload_enabled, self.idle_unload_minutes) {
            (false, _) => 0,
            (true, 0) => 60,
            (true, m) => m.clamp(15, 240),
        };
        if self.idle_max_ram_gb > 0 {
            self.idle_max_ram_gb = (self.idle_max_ram_gb.clamp(4, cap) / 2 * 2).max(4);
        }
        let eff = pick(self.idle_max_ram_gb > 0, self.idle_max_ram_gb, cap);
        self.in_use_max_ram_gb = (self.in_use_max_ram_gb.clamp(4, eff) / 2 * 2).max(4);
        self.idle_after_minutes = self.idle_after_minutes.clamp(2, 120);
        let c = self.idle_compute_pct.clamp(25, 100);
        self.idle_compute_pct = ((c + 12) / 25 * 25).clamp(25, 100);
        self
    }
    fn unload_label(&self) -> String {
        let m = self.idle_unload_minutes;
        if !self.idle_unload_enabled || m == 0 {
            "Always loaded".into()
        } else if m >= 60 && m.is_multiple_of(60) {
            format!("{} hr", m / 60)
        } else {
            format!("{m} min")
        }
    }
    fn toggle_day(&mut self, day: &str) {
        if let Some(p) = self.schedule_days.iter().position(|x| x == day) {
            if self.schedule_days.len() > 1 {
                self.schedule_days.remove(p);
            }
        } else {
            self.schedule_days.push(day.to_owned());
        }
    }
    fn step_hour(&mut self, q: bool, st: bool, d: u8) {
        let s = match (q, st) {
            (false, true) => &mut self.schedule_start_hour,
            (false, false) => &mut self.schedule_end_hour,
            (true, true) => &mut self.quiet_start_hour,
            (true, false) => &mut self.quiet_end_hour,
        };
        *s = (*s + d) % 24;
    }
    fn step_ram(&mut self, iu: bool, delta: Option<i16>, cap: u16) -> String {
        let cap = cap.clamp(4, 512);
        let d = i32::from(delta.unwrap_or(0));
        if iu {
            let lim = pick(
                self.idle_max_ram_gb == 0,
                cap,
                self.idle_max_ram_gb.min(cap),
            );
            let cur = self.in_use_max_ram_gb.min(lim);
            let n = (i32::from(cur) + d).clamp(4, i32::from(lim)) as u16;
            self.in_use_max_ram_gb = n;
            return format!("In-Use Max RAM cap set to {n} GB.");
        }
        self.idle_max_ram_gb = delta.map_or(0, |_| {
            let cur = match self.idle_max_ram_gb {
                0 if d > 0 => cap.saturating_sub(4).max(4),
                0 => cap,
                v => v.min(cap),
            };
            (i32::from(cur) + d).clamp(4, i32::from(cap)) as u16
        });
        let g = self.idle_max_ram_gb;
        pick(
            g == 0,
            "Idle Max RAM cap set to Auto.".into(),
            format!("Idle Max RAM cap set to {g} GB."),
        )
    }
    pub fn load_readonly(dir: &Path) -> Self {
        let p = dir.join(SETTINGS_FILE);
        read_bounded_json::<Self>(&p, 64 * 1024)
            .ok()
            .flatten()
            .unwrap_or_default()
            .sanitized(512)
    }
    pub fn save_field_scoped_merge(
        dir: &Path,
        base: &Self,
        draft: &Self,
        max_cap_gb: u16,
    ) -> Result<Self, String> {
        Self::save_field_scoped_merge_with_daemon(dir, base, draft, None, false, max_cap_gb)
    }
    fn save_field_scoped_merge_with_daemon(
        dir: &Path,
        base: &Self,
        draft: &Self,
        daemon_base: Option<&DarkbloomDaemonSettings>,
        pending: bool,
        max_cap_gb: u16,
    ) -> Result<Self, String> {
        let p = dir.join(SETTINGS_FILE);
        reject_symlink_path(&p).map_err(|e| format!("Unsafe settings path: {e}"))?;
        let object = |value| match value {
            Some(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let raw_disk = object(read_bounded_json::<Value>(&p, 64 * 1024).ok().flatten());
        let mut disk_settings = serde_json::from_value::<Self>(Value::Object(raw_disk.clone()))
            .unwrap_or_default()
            .sanitized(512);
        if pending {
            // Neither disk nor the last daemon snapshot may reflect the submitted values yet.
            disk_settings.copy_native_from(base);
        } else if let Some(ds) = daemon_base {
            ds.apply_to(&mut disk_settings, 512);
        }
        let settings_map = |settings: &Self| object(serde_json::to_value(settings).ok());
        let base_map = settings_map(base);
        let draft_map = settings_map(draft);
        let mut merged_map = settings_map(&disk_settings);
        for (k, v) in draft_map {
            if base_map.get(&k) != Some(&v) {
                merged_map.insert(k, v);
            }
        }
        let merged = serde_json::from_value::<Self>(Value::Object(merged_map))
            .unwrap_or_else(|_| draft.clone())
            .sanitized(max_cap_gb);
        let mut out_map = raw_disk;
        out_map.extend(settings_map(&merged));
        let b = serde_json::to_vec_pretty(&Value::Object(out_map))
            .map_err(|e| format!("Serialize error: {e}"))?;
        write_owner_only_atomically(&p, &b).map_err(|e| format!("Save failed: {e}"))?;
        Ok(merged)
    }
    fn copy_native_from(&mut self, source: &Self) {
        self.schedule_enabled = source.schedule_enabled;
        self.schedule_days.clone_from(&source.schedule_days);
        self.schedule_start_hour = source.schedule_start_hour;
        self.schedule_end_hour = source.schedule_end_hour;
        self.idle_unload_enabled = source.idle_unload_enabled;
        self.idle_unload_minutes = source.idle_unload_minutes;
        self.auto_update = source.auto_update;
        self.startup_preload = source.startup_preload;
    }
    fn same_schedule(&self, other: &Self) -> bool {
        self.schedule_enabled == other.schedule_enabled
            && self.schedule_days == other.schedule_days
            && self.schedule_start_hour == other.schedule_start_hour
            && self.schedule_end_hour == other.schedule_end_hour
    }
    fn same_unload(&self, other: &Self) -> bool {
        self.idle_unload_enabled == other.idle_unload_enabled
            && self.idle_unload_minutes == other.idle_unload_minutes
    }
    fn native_daemon_fields_eq(&self, other: &Self) -> bool {
        self.same_schedule(other)
            && self.same_unload(other)
            && self.auto_update == other.auto_update
            && self.startup_preload == other.startup_preload
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DarkbloomDaemonSettings {
    pub revision: String,
    pub name: Option<String>,
    pub idle_minutes: Option<u16>,
    pub auto_update: Option<bool>,
    pub startup_preload: Option<bool>,
    pub schedule_enabled: Option<bool>,
    pub schedule_days: Option<Vec<String>>,
    pub schedule_start_hour: Option<u8>,
    pub schedule_end_hour: Option<u8>,
}
impl DarkbloomDaemonSettings {
    fn apply_to(&self, dst: &mut DarkbloomUiSettings, max_cap_gb: u16) {
        if let Some(minutes) = self.idle_minutes {
            dst.idle_unload_enabled = minutes != 0;
            dst.idle_unload_minutes = minutes;
        }
        dst.auto_update = self.auto_update.unwrap_or(dst.auto_update);
        dst.startup_preload = self.startup_preload.unwrap_or(dst.startup_preload);
        dst.schedule_enabled = self.schedule_enabled.unwrap_or(dst.schedule_enabled);
        if let Some(days) = &self.schedule_days
            && !days.is_empty()
        {
            dst.schedule_days = days.clone();
        }
        dst.schedule_start_hour = self.schedule_start_hour.unwrap_or(dst.schedule_start_hour);
        dst.schedule_end_hour = self.schedule_end_hour.unwrap_or(dst.schedule_end_hour);
        *dst = dst.clone().sanitized(max_cap_gb);
    }
}

type DbLoopbackConn = cloak_core::darkbloom_mcp::ConnectionFile;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DarkbloomActiveOp {
    pub id: String,
    pub action: String,
    pub state: String,
    pub model: Option<String>,
    pub progress: Option<f64>,
    pub verification_url: Option<String>,
    pub user_code: Option<String>,
    pub message: Option<String>,
}

pub(crate) struct DarkbloomProbeOutcome {
    pub telemetry: DarkbloomTelemetry,
    pub daemon_settings: Option<DarkbloomDaemonSettings>,
    pub active_operations: Vec<DarkbloomActiveOp>,
    pub host_power: HostPowerThermal,
    op_result: Option<Result<(), String>>,
    pub err: Option<(u16, String, String)>,
    pub timestamp: String,
}

enum SettingsApplyOutcome {
    AppliedToDaemon {
        merged: DarkbloomUiSettings,
        new_daemon_settings: Option<DarkbloomDaemonSettings>,
        action_id: String,
        pending: bool,
        pending_revision: Option<String>,
    },
    SavedLocallyUnsupported {
        merged: DarkbloomUiSettings,
    },
    Conflict {
        detail: String,
        live_daemon_settings: DarkbloomDaemonSettings,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeaseKind {
    Running(bool),
    Starting,
    Paused,
    Idle,
    /// `0` = not checked, `1` = connection file rejected, `2` = installed/stopped, `3` = not installed.
    Unavailable(u8),
    Stale,
}

#[derive(Debug, Clone)]
pub(crate) struct DarkbloomLease {
    pub kind: LeaseKind,
    pub badge: &'static str,
    pub tone: T,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct DarkbloomModelEntry {
    pub id: String,
    pub display_name: String,
    pub size_gb: Option<f64>,
    pub memory_gb: Option<f64>,
    pub quantization: Option<String>,
    pub context_length: Option<u64>,
    pub downloaded: bool,
    pub serving: bool,
    pub loaded: bool,
    pub eligible: bool,
    pub network: bool,
    pub in_autopilot_pool: bool,
    pub pinned: bool,
    pub chip_median_micro_usd_day: Option<u64>,
}
impl DarkbloomModelEntry {
    fn status(&self, row: bool) -> &'static str {
        if self.serving {
            "Serving"
        } else if self.loaded {
            "Loaded"
        } else if self.downloaded {
            "Downloaded"
        } else if !self.eligible {
            "Exceeds cap"
        } else {
            pick(row, "Fits RAM", "Not downloaded")
        }
    }
    fn earn(&self, ok: bool) -> Option<String> {
        let u = self.chip_median_micro_usd_day.filter(|v| ok && *v > 0)?;
        Some(format!("~{}/day", format_usd_micros(u)))
    }
    fn pool(&self) -> Option<&'static str> {
        self.pinned
            .then_some("Pinned")
            .or(self.in_autopilot_pool.then_some("In pool"))
    }
    fn sub(&self, ok: bool, full: bool) -> String {
        let mut parts = Vec::new();
        parts.extend(self.size_gb.map(|size| format!("{size:.1} GB")));
        if full {
            parts.extend(self.memory_gb.map(|ram| format!("{ram:.1} GB RAM")));
        }
        parts.extend(self.quantization.clone());
        parts.extend(self.context_length.and_then(fmt_ctx));
        parts.extend(self.earn(ok));
        if full {
            parts.push(self.status(false).into());
            parts.extend(self.pool().map(str::to_owned));
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct DarkbloomTelemetry {
    pub status: Option<Value>,
    pub models: Vec<DarkbloomModelEntry>,
    pub models_error: Option<String>,
    pub pin_budget_gb: Option<f64>,
    pub hardware: Option<Value>,
    pub cooling: Option<Value>,
    pub hardware_error: Option<String>,
    pub earnings: Option<Value>,
    pub earnings_error: Option<String>,
}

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
impl DarkbloomState {
    pub fn from_loaded_settings(
        settings: DarkbloomUiSettings,
        active_local_benchmark: Option<String>,
    ) -> Self {
        Self {
            applied_settings: settings.clone(),
            settings,
            active_local_benchmark,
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
        if let Some(daemon) = &self.daemon_settings {
            daemon.apply_to(draft, self.settings_ram_cap_gb());
            self.synced_settings_revision = Some(daemon.revision.clone());
        }
    }
    fn replace_draft(&mut self, settings: DarkbloomUiSettings) {
        self.settings = settings.clone();
        self.applied_settings = settings;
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
        let (saved, draft) = (&self.applied_settings, &self.settings);
        let ram = saved.idle_max_ram_gb != draft.idle_max_ram_gb
            || saved.in_use_serve != draft.in_use_serve
            || saved.in_use_max_ram_gb != draft.in_use_max_ram_gb;
        let qos = saved.idle_after_minutes != draft.idle_after_minutes
            || saved.idle_compute_pct != draft.idle_compute_pct
            || saved.pause_on_battery != draft.pause_on_battery
            || saved.pause_on_high_thermal != draft.pause_on_high_thermal
            || saved.quiet_hours_enabled != draft.quiet_hours_enabled
            || saved.quiet_start_hour != draft.quiet_start_hour
            || saved.quiet_end_hour != draft.quiet_end_hour;
        let handoff = saved.darkbloom_local_handoff != draft.darkbloom_local_handoff;
        [
            ("Serving Mode", saved.serving_mode != draft.serving_mode),
            ("Instant Handoff", handoff),
            ("Schedule", !saved.same_schedule(draft)),
            ("Idle Unload", !saved.same_unload(draft)),
            ("Auto-Updates", saved.auto_update != draft.auto_update),
            (
                "Startup Preload",
                saved.startup_preload != draft.startup_preload,
            ),
            ("RAM Caps", ram),
            ("QoS", qos),
        ]
        .into_iter()
        .filter_map(|(label, changed)| changed.then_some(label))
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
            self.settings = draft;
            self.applied_settings = applied;
            self.draft_revision = rev;
            self.settings_apply_conflict = None;
        } else if let Some(dir) = dir {
            self.reset_draft_from_disk(DarkbloomUiSettings::load_readonly(dir));
        }
    }
    pub fn is_live_connected(&self) -> bool {
        let ok = self.stale_reason.is_none() && self.connection_error.is_none();
        ok && self.telemetry.status.as_ref().is_some_and(st_run)
    }
    pub fn detected_ram_cap_gb(&self) -> Option<u16> {
        let st = self.telemetry.status.as_ref();
        let even = |v: f64| ((v.floor().min(512.0) as u16) / 2 * 2).max(4);
        let pin = self.telemetry.pin_budget_gb.or_else(|| st.and_then(st_pin));
        let pin = pin.filter(|v| v.is_finite() && *v >= 4.0).map(even);
        let sr = st.and_then(|s| {
            let d = obj(s, "daemon");
            jf(obj(d, "memory"), "totalGb").or_else(|| jf(obj(d, "machine"), "memoryGb"))
        });
        let hr = self
            .telemetry
            .hardware
            .as_ref()
            .and_then(|h| jf(obj(obj(h, "topology"), "memory"), "totalGb"));
        let tot = sr
            .or(hr)
            .filter(|v| v.is_finite() && *v >= 8.0)
            .map(|v| even(v * 0.75));
        pin.or(tot).map(|v| v.clamp(4, 512))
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
        self.connection_error = None;
        self.last_control_note = None;
        self.auto_refresh_done = down;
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
        self.auto_refresh_done = true;
        self.has_completed_probe = true;
        self.last_updated_label = Some(ts);
        self.host_power = host_power;
        if let Some((code, kind, det)) = err {
            self.clear_cached_telemetry();
            let sr = (!is_unavail(&kind)).then(|| format!("Loopback error ({kind}): {det}"));
            self.stale_reason = sr;
            self.connection_error = Some((code, kind, det));
            return;
        }
        self.connection_error = None;
        self.stale_reason = None;
        self.active_operations = active_operations;
        if tel.status.as_ref().is_some_and(st_run) {
            self.had_previous_snapshot = true;
        } else {
            self.pending_op = None;
        }
        tel.pin_budget_gb = tel
            .pin_budget_gb
            .or_else(|| tel.status.as_ref().and_then(st_pin));
        self.telemetry = tel;
        self.daemon_settings = daemon_settings;
        if self.saving_settings_draft_rev.is_some() {
            // Only the save callback can establish the new baseline while a save is in flight.
            return;
        }
        let Some(ds) = &self.daemon_settings else {
            self.synced_settings_revision = None;
            self.pending_settings_sync_from_rev = None;
            self.settings_apply_conflict = None;
            return;
        };
        if let Some((revision, since)) = &self.pending_settings_sync_from_rev
            && ds.revision == *revision
            && since.elapsed() < Duration::from_secs(15)
        {
            return;
        }
        let advanced = self
            .pending_settings_sync_from_rev
            .take()
            .is_some_and(|(revision, _)| ds.revision != revision);
        let mut from_daemon = self.applied_settings.clone();
        ds.apply_to(&mut from_daemon, self.settings_ram_cap_gb());
        let matches_base = from_daemon.native_daemon_fields_eq(&self.applied_settings);
        self.settings_apply_conflict = if advanced && matches_base {
            // Our save landed. Keep any edits made while waiting for the new revision.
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
                    "Darkbloom settings changed outside Cloak (synced {}, live {}). \
                     Reload daemon settings before saving.",
                    end_truncate(prev, 20),
                    end_truncate(&ds.revision, 20),
                )),
                None if !matches_base => Some(format!(
                    "Live Darkbloom daemon settings (rev {}) differ from your \
                     local draft baseline. Reload daemon settings before saving.",
                    end_truncate(&ds.revision, 20),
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
        let d = "Connected with 0 serving models for current RAM cap.".into();
        ("No serving models reported", d)
    }
}

fn st_run(v: &Value) -> bool {
    jb(v, "daemonRunning")
}
fn st_pin(v: &Value) -> Option<f64> {
    jf(obj(obj(v, "daemon"), "memory"), "pinBudgetGb")
}
fn st_pair(v: &Value) -> Option<String> {
    let p = obj(v, "daemon").get("pair").filter(|x| !x.is_null())?;
    let model = text_or(p, "model", "Cluster model");
    let state = text_or(p, "state", "paired");
    let role = pick(jb(p, "leads"), "Lead Mac", "Worker Mac");
    Some(format!("{model} · {state} ({role})"))
}
fn active_model_names(models: &[Value], empty: &str) -> String {
    let names: Vec<_> = models
        .iter()
        .filter_map(|m| vs(m, &["displayName", "id"]))
        .collect();
    if names.is_empty() {
        empty.to_owned()
    } else {
        names.join(", ")
    }
}
fn pool_counts(autopilot: &Value) -> (usize, usize) {
    let count = |key| arr(autopilot, key).iter().filter_map(Value::as_str).count();
    (count("selected"), count("pinned"))
}
fn st_strs(v: &Value, k: &str) -> Vec<String> {
    arr(v, k)
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
pub(crate) fn is_apple_silicon_host(c: &PlatformCapabilities) -> bool {
    c.local_darkbloom_hosting
}
fn is_dev_channel(fixture: bool) -> bool {
    if let Ok(ch) = std::env::var("CLOAK_CHANNEL") {
        let t = ch.trim();
        if t.eq_ignore_ascii_case("dev") {
            return true;
        }
        if t.eq_ignore_ascii_case("prod") {
            return false;
        }
    }
    if fixture || cfg!(debug_assertions) {
        return true;
    }
    static EXE_DEV: OnceLock<bool> = OnceLock::new();
    *EXE_DEV.get_or_init(|| {
        let exe = std::env::current_exe().ok();
        let Some(dir) = exe.as_deref().and_then(Path::parent) else {
            return false;
        };
        let has = |p: &Path| {
            let n = p.file_name().and_then(|n| n.to_str());
            n.is_some_and(|n| n.to_ascii_lowercase().contains("cloak dev"))
        };
        if has(dir) {
            return true;
        }
        if PlatformCapabilities::current().is_macos()
            && dir.file_name().and_then(|n| n.to_str()) == Some("MacOS")
            && let Some(c) = dir.parent()
        {
            if c.parent().is_some_and(has) {
                return true;
            }
            if let Ok(xml) = std::fs::read_to_string(c.join("Info.plist"))
                && let Some(id) = xml
                    .split_once("<key>CFBundleIdentifier</key>")
                    .and_then(|(_, r)| r.split_once("<string>"))
                    .and_then(|(_, r)| r.split_once("</string>"))
                    .map(|(v, _)| v.trim())
            {
                return id == "sh.regents.cloak.dev" || id.starts_with("sh.regents.cloak.dev.");
            }
        }
        false
    })
}
fn is_unavail(c: &str) -> bool {
    matches!(
        c,
        "darkbloom_not_running" | "darkbloom_connection_unsafe" | "darkbloom_connection_invalid"
    )
}
fn fmt_h(h: u8) -> String {
    format!("{:02}:00", h % 24)
}
fn pct(r: f64) -> u64 {
    if !r.is_finite() || r <= 0.0 {
        return 0;
    }
    let s = format!("{:.0}", r.clamp(0.0, 1.0) * 100.0);
    s.parse().unwrap_or(0).min(100)
}
fn fmt_tok(n: u64) -> String {
    match n {
        1_000_000_000.. => format!("{:.1}B", (n as f64) / 1e9),
        1_000_000.. => format!("{:.1}M", (n as f64) / 1e6),
        1_000.. => format!("{:.1}K", (n as f64) / 1e3),
        _ => n.to_string(),
    }
}
fn fmt_ctx(n: u64) -> Option<String> {
    if n >= 1_000_000 && n.is_multiple_of(1_000_000) {
        Some(format!("{}M ctx", n / 1_000_000))
    } else if n >= 1_000_000 {
        Some(format!("{:.1}M ctx", (n as f64) / 1e6))
    } else if n >= 1_000 {
        Some(format!("{}K ctx", n / 1_000))
    } else {
        None
    }
}
fn ins_micros(o: &Value) -> u64 {
    let f = || {
        ju(o, "workMicroUsd")
            .unwrap_or(0)
            .saturating_add(ju(o, "baseRewardMicroUsd").unwrap_or(0))
    };
    ju(o, "totalMicroUsd").unwrap_or_else(f)
}
fn summarize_insights(ins: &Value) -> (u64, u64, u64, u64, Vec<&Value>) {
    let days: Vec<&Value> = arr(ins, "days").iter().rev().take(31).collect();
    let tot = ins.get("totals").filter(|t| t.is_object());
    let total = |key| {
        tot.and_then(|summary| ju(summary, key)).unwrap_or_else(|| {
            days.iter()
                .filter_map(|day| ju(day, key))
                .fold(0, u64::saturating_add)
        })
    };
    let amount = tot.map(ins_micros).unwrap_or_else(|| {
        days.iter()
            .map(|day| ins_micros(day))
            .fold(0, u64::saturating_add)
    });
    (
        amount,
        total("jobs"),
        total("promptTokens"),
        total("completionTokens"),
        days,
    )
}

pub(crate) fn sanitize_loopback_endpoint(raw: &str) -> Option<String> {
    let t = raw.trim();
    let bad = |b: u8| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\';
    if t.is_empty() || t.len() > 256 || t.bytes().any(bad) {
        return None;
    }
    let no_q = t.split(['?', '#']).next().unwrap_or("");
    if !no_q
        .as_bytes()
        .get(..7)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
    {
        return None;
    }
    let rest = &no_q[7..];
    let (auth, path) = rest.find('/').map_or((rest, ""), |i| rest.split_at(i));
    if auth.is_empty() || auth.contains('@') {
        return None;
    }
    let low = auth.to_ascii_lowercase();
    let port = low
        .strip_prefix("[::1]")
        .or_else(|| low.strip_prefix("127.0.0.1"))
        .or_else(|| low.strip_prefix("localhost"))?;
    if !port.is_empty() {
        let d = port.strip_prefix(':')?;
        let ok = !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit());
        if !ok || d.parse::<u16>().ok().is_none_or(|p| p == 0) {
            return None;
        }
    }
    Some(format!("http://{auth}{path}"))
}

pub(crate) fn evaluate_darkbloom_lease(
    status: Option<&Value>,
    conn_err: Option<&(u16, String, String)>,
    stale: Option<&str>,
    had_prev: bool,
    preemption: Option<&(&'static str, String)>,
) -> DarkbloomLease {
    let mk = |kind, badge, tone, detail| DarkbloomLease {
        kind,
        badge,
        tone,
        detail,
    };
    let sp = pick(
        had_prev,
        "Last snapshot invalidated",
        "Loopback status unavailable",
    );
    let sb = "Stale / Disconnected";
    let unavailable = |code, detail| {
        let badge = "Unavailable / Not Running";
        mk(LeaseKind::Unavailable(code), badge, T::Neutral, detail)
    };
    if let Some(r) = stale {
        return mk(LeaseKind::Stale, sb, T::ErrorRed, format!("{sp}: {r}"));
    }
    if let Some((_, code, det)) = conn_err {
        if is_unavail(code) {
            let not_run = code == "darkbloom_not_running";
            let h = pick(not_run, "Darkbloom not running", "Connection rejected");
            let d = format!("{h} · {det}");
            return unavailable(pick(not_run, 2, 1), d);
        }
        let d = format!("{sp}: {code}: {det}");
        return mk(LeaseKind::Stale, sb, T::ErrorRed, d);
    }
    let Some(st) = status else {
        let d = "Local Darkbloom not checked yet · Click Refresh Local Service.".into();
        return unavailable(0, d);
    };
    let (ag, d) = (obj(st, "actionGraph"), obj(st, "daemon"));
    if !st_run(st) {
        let inst = jb(st, "installed");
        let a = "Installed, control service stopped.";
        let fb = pick(inst, a, "Install Apple-signed Darkbloom.");
        let det = arr(ag, "blockers")
            .first()
            .and_then(|b| js(b, "detail"))
            .unwrap_or_else(|| fb.into());
        return unavailable(pick(inst, 2, 3), det);
    }
    let state = text_or(d, "state", "stopped").to_ascii_lowercase();
    if matches!(state.as_str(), "paused" | "yielded" | "preempted") {
        let msg = js(d, "readiness").unwrap_or_else(|| format!("Darkbloom reports {state}."));
        return mk(LeaseKind::Paused, "Paused", T::SecurityOrange, msg);
    }
    let (am, pin) = (arr(d, "activeModels"), st_pin(st));
    let serving = am.iter().any(|m| jb(m, "serving"));
    if matches!(state.as_str(), "running" | "starting")
        && let Some((src, fg)) = preemption
    {
        let msg = format!("{src} active ({fg}). Darkbloom has not confirmed a pause.");
        let (kind, badge) = pick(
            state == "starting",
            (LeaseKind::Starting, "Starting"),
            (LeaseKind::Running(false), "Running"),
        );
        return mk(kind, badge, T::SecurityOrange, msg);
    }
    if state == "starting" {
        return mk(
            LeaseKind::Starting,
            "Starting",
            T::InfoBlue,
            "Darkbloom is starting.".into(),
        );
    }
    if state == "running" {
        let (ap, ps) = (obj(d, "autopilot"), js(d, "providerStatus"));
        let ap_live = jb(ap, "enabled") && !jb(ap, "paused");
        let e_src = js(ag, "stage").as_deref() == Some("earning")
            || (serving && (ap_live || ps.as_deref() == Some("online")));
        let earn = jb(st, "networkServingAllowed")
            && jb(d, "linked")
            && ps.as_deref() != Some("untrusted")
            && e_src;
        let mt = active_model_names(am, "on-demand weights");
        let ram = match (jf(obj(d, "memory"), "activeGb"), pin) {
            (Some(a), Some(p)) => format!(" · {a:.1} / {p:.1} GB RAM"),
            (Some(a), None) => format!(" · {a:.1} GB RAM active"),
            (None, Some(p)) => format!(" · {p:.1} GB pin cap"),
            (None, None) => String::new(),
        };
        let b = if earn {
            pick(serving, "Running / Serving · Earning", "Running · Earning")
        } else {
            pick(serving, "Running / Serving", "Running")
        };
        let det = format!("{b} ({mt}){ram}.");
        return mk(LeaseKind::Running(earn), b, T::LiveGreen, det);
    }
    let cnt = ju(ag, "downloadedModelCount").unwrap_or(0) as usize;
    let dl = human_plural(cnt, "downloaded model", "downloaded models");
    let cap = pin.map_or(String::new(), |p| format!(" · {p:.1} GB pin cap"));
    let det = format!("Darkbloom reports {state} ({dl}{cap}).");
    mk(LeaseKind::Idle, "Connected · Idle", T::InfoBlue, det)
}

fn parse_models(v: &Value, ap: &Value, net_ok: bool) -> (Vec<DarkbloomModelEntry>, Option<f64>) {
    let (ap_on, sel, pins) = (
        jb(ap, "enabled"),
        st_strs(ap, "selected"),
        st_strs(ap, "pinned"),
    );
    let mut medians = std::collections::BTreeMap::new();
    if net_ok && let Some(host) = js(v, "chip") {
        for model in arr(obj(v, "networkEarnings"), "models") {
            let chip = arr(model, "byChip")
                .iter()
                .find(|c| js(c, "chip").is_some_and(|name| name.eq_ignore_ascii_case(&host)));
            if let Some(id) = js(model, "id")
                && let Some(median) = chip.and_then(|c| ju(c, "medianMicroUsdPerMachineDay"))
            {
                medians.entry(id.to_ascii_lowercase()).or_insert(median);
            }
        }
    }
    let ms = arr(v, "models")
        .iter()
        .filter_map(|r| {
            let id = js(r, "id")?;
            let med = medians.get(&id.to_ascii_lowercase()).copied();
            Some(DarkbloomModelEntry {
                display_name: vs(r, &["displayName", "name"]).unwrap_or_else(|| id.clone()),
                size_gb: jf(r, "sizeGb"),
                memory_gb: jf(r, "memoryGb"),
                quantization: js(r, "quantization"),
                context_length: ju(r, "contextLength"),
                downloaded: jb(r, "downloaded"),
                serving: jb(r, "serving"),
                loaded: jb(r, "loaded"),
                eligible: vb(r, &["eligible"]).unwrap_or(true),
                network: vb(r, &["network"]).unwrap_or(true),
                in_autopilot_pool: ap_on && sel.contains(&id),
                pinned: ap_on && pins.contains(&id),
                chip_median_micro_usd_day: med,
                id,
            })
        })
        .collect();
    (ms, jf(v, "pinBudgetGb"))
}

pub(crate) fn darkbloom_model_to_work_row(m: &DarkbloomModelEntry) -> WorkItemRow {
    let st = m.status(true);
    let facet = if m.in_autopilot_pool || m.pinned {
        "Autopilot"
    } else {
        pick(m.downloaded, "Downloaded", "All")
    };
    let pl = m.pool().unwrap_or("Not enrolled").into();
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
            ("Autopilot".into(), pl),
        ],
        ..WorkItemRow::base(WorkTabId::Darkbloom, m.id.clone())
    }
}

fn parse_hour_hhmm(raw: &str) -> Option<u8> {
    let head = raw.trim().split(':').next()?.trim();
    if head.is_empty() || head.len() > 2 || !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    head.parse::<u8>().ok().filter(|&h| h < 24)
}

fn parse_daemon_settings(state: &Value) -> Option<DarkbloomDaemonSettings> {
    let s = state.get("settings").filter(|v| v.is_object())?;
    let revision = js(s, "revision").or_else(|| ju(s, "revision").map(|n| n.to_string()))?;
    let raw_schedule = s.get("schedule");
    let schedule = raw_schedule.filter(|v| v.is_object());
    let window = schedule.and_then(|sc| arr(sc, "windows").first());
    let hour = |key: &str| parse_hour_hhmm(&js(window?, key)?);
    let days = window.map(|w| ordered_days(&st_strs(w, "days")));
    Some(DarkbloomDaemonSettings {
        revision,
        name: js(s, "name"),
        idle_minutes: ju(s, "idleMinutes").and_then(|m| u16::try_from(m.min(240)).ok()),
        auto_update: vb(s, &["autoUpdate"]),
        startup_preload: vb(s, &["startupPreload"]),
        schedule_enabled: if raw_schedule.is_some_and(Value::is_null) {
            Some(false)
        } else {
            schedule.and_then(|sc| vb(sc, &["enabled"]))
        },
        schedule_days: days.filter(|days| !days.is_empty()),
        schedule_start_hour: hour("start"),
        schedule_end_hour: hour("end"),
    })
}

type DaemonError = (u16, &'static str, String);
type CanSend = Arc<dyn Fn() -> bool + Send + Sync>;

fn redacted_error((_, _, message): DaemonError) -> String {
    redact_diagnostic_text(&message)
}

fn daemon_pid(status: &Value) -> Option<u32> {
    ju(obj(status, "daemon"), "pid")?.try_into().ok()
}

fn read_daemon_state(
    conn: &DbLoopbackConn,
    cancel: &AtomicBool,
    can_send: &dyn Fn() -> bool,
) -> Result<Value, DaemonError> {
    loopback_control_json(conn, "GET", "/control/v1/state", None, cancel, can_send)
}

fn load_verified_loopback_conn(
    home: &Path,
    expected_pid: u32,
) -> Result<DbLoopbackConn, DaemonError> {
    if expected_pid == 0 {
        return Err((
            502,
            "darkbloom_connection_invalid",
            "Missing verified Darkbloom daemon PID.".into(),
        ));
    }
    let conn = cloak_core::darkbloom_mcp::load_connection(home)?;
    if conn.pid != expected_pid {
        return Err((
            409,
            "darkbloom_connection_changed",
            "Darkbloom daemon restarted during check. Click Refresh before applying.".into(),
        ));
    }
    Ok(conn)
}

fn scrub_conn_text(raw: &str, token: &str) -> String {
    let trimmed = raw.trim();
    if token.is_empty() {
        redact_diagnostic_text(trimmed)
    } else {
        redact_diagnostic_text(&trimmed.replace(token, "[redacted]"))
    }
}

fn action_state(action: &Value, token: &str, label: &str) -> Result<String, (String, String)> {
    let state = js(action, "state").unwrap_or_default().to_ascii_lowercase();
    if matches!(
        state.as_str(),
        "failed" | "rejected" | "error" | "interrupted" | "cancelled" | "canceled"
    ) {
        let message = js(action, "message")
            .or_else(|| js(action, "error"))
            .map(|m| end_truncate(&scrub_conn_text(&m, token), 240))
            .unwrap_or_else(|| format!("{label} {state}."));
        Err((state, message))
    } else {
        Ok(state)
    }
}

fn action_succeeded(state: &str) -> bool {
    matches!(state, "succeeded" | "completed" | "done" | "ok" | "applied")
}

fn loopback_control_json(
    conn: &DbLoopbackConn,
    method: &str,
    path: &str,
    body: Option<&Value>,
    cancel: &AtomicBool,
    can_send: &dyn Fn() -> bool,
) -> Result<Value, DaemonError> {
    if !path.starts_with("/control/v1/") {
        return Err((
            400,
            "invalid_control_path",
            "Invalid Darkbloom control API path.".into(),
        ));
    }
    let payload = match body {
        Some(v) => serde_json::to_vec(v).map_err(|e| (400, "invalid_request", e.to_string()))?,
        None => Vec::new(),
    };
    let auth = format!("Bearer {}", conn.token);
    let limits = LoopbackHttpLimits {
        max_header_bytes: 65_536,
        max_body_bytes: MAX_LOOPBACK_HTTP_BYTES,
        connect_timeout: LOOPBACK_CONNECT_TIMEOUT,
        read_slice: Duration::from_millis(200),
        reject_redirects: false,
        deadline: Instant::now() + LOOPBACK_IO_TIMEOUT,
    };
    let resp = loopback_http_request_checked(
        SocketAddr::from(([127, 0, 0, 1], conn.port)),
        method,
        path,
        &[
            ("Authorization", auth.as_str()),
            ("Accept", "application/json"),
        ],
        &payload,
        (limits, Some(cancel)),
        can_send,
    )
    .map_err(map_darkbloom_http_error)?;
    let (status, body_bytes) = (resp.status, resp.body);
    if !(200..300).contains(&status) {
        let parsed = serde_json::from_slice::<Value>(&body_bytes).ok();
        let detail = parsed
            .as_ref()
            .and_then(|p| p.get("error").or_else(|| p.get("message")))
            .and_then(Value::as_str)
            .or_else(|| std::str::from_utf8(&body_bytes).ok())
            .map(|s| scrub_conn_text(s, &conn.token))
            .filter(|s| !s.is_empty())
            .map(|s| end_truncate(&s, 240))
            .unwrap_or_else(|| format!("Darkbloom control API returned HTTP {status}."));
        return Err((status, "darkbloom_api_error", detail));
    }
    if body_bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice::<Value>(&body_bytes).map_err(|_| {
        (
            502,
            "darkbloom_bad_response",
            "Darkbloom control API returned malformed JSON.".into(),
        )
    })
}

struct SettingsApplyRequest {
    dir: PathBuf,
    home: PathBuf,
    ctx: DomainMcpCallContext,
    base: DarkbloomUiSettings,
    draft: DarkbloomUiSettings,
    expected_rev: Option<String>,
    known_name: Option<String>,
    max_cap_gb: u16,
    cancel: Arc<AtomicBool>,
    can_send: CanSend,
}

fn apply_darkbloom_settings_blocking(
    req: SettingsApplyRequest,
) -> Result<SettingsApplyOutcome, String> {
    let (dir, home, ctx) = (&req.dir, &req.home, &req.ctx);
    let (base, draft, max_cap_gb) = (&req.base, &req.draft, req.max_cap_gb);
    let can_send = req.can_send.as_ref();
    let check_cancel = || {
        if !can_send() {
            Err("Settings apply cancelled.".to_owned())
        } else {
            Ok(())
        }
    };
    check_cancel()?;
    let status = dispatch_darkbloom_mcp_tool_with_action_check(
        home,
        "cloak_darkbloom_status",
        &json!({}),
        ctx,
        can_send,
    )
    .map_err(redacted_error)?;
    if !st_run(&status) {
        return Err(
            "Darkbloom local daemon is not running on 127.0.0.1. Start Darkbloom and refresh."
                .into(),
        );
    }
    let pid = daemon_pid(&status).ok_or("Darkbloom status missing live daemon PID.")?;
    let conn = load_verified_loopback_conn(home, pid).map_err(redacted_error)?;
    check_cancel()?;
    let read_state = || read_daemon_state(&conn, &req.cancel, can_send);
    let live_state = read_state().map_err(redacted_error)?;
    let save_unsupported = || {
        check_cancel()?;
        let merged = DarkbloomUiSettings::save_field_scoped_merge(dir, base, draft, max_cap_gb)?;
        Ok(SettingsApplyOutcome::SavedLocallyUnsupported { merged })
    };
    let Some(live_ds) = parse_daemon_settings(&live_state) else {
        return save_unsupported();
    };
    if req.expected_rev.as_deref() != Some(live_ds.revision.as_str()) {
        let detail = match req.expected_rev.as_deref() {
            Some(exp) => format!(
                "Darkbloom settings changed outside Cloak (expected revision {}, \
                 live daemon is {}). Click Refresh or Reload Daemon Settings before saving.",
                end_truncate(exp, 20),
                end_truncate(&live_ds.revision, 20),
            ),
            None => format!(
                "Live Darkbloom daemon is at revision {}, but Cloak had not synced daemon \
                 settings yet. Click Refresh before saving to avoid overwriting daemon settings.",
                end_truncate(&live_ds.revision, 20),
            ),
        };
        return Ok(SettingsApplyOutcome::Conflict {
            detail,
            live_daemon_settings: live_ds,
        });
    }
    check_cancel()?;
    let resolved_name = live_ds
        .name
        .as_deref()
        .or(req.known_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("this-mac");
    let final_name: String = resolved_name.chars().take(80).collect();
    let idle_minutes = pick(draft.idle_unload_enabled, draft.idle_unload_minutes, 0);
    let action_id = Uuid::new_v4().to_string();
    let mut payload = json!({
        "id": action_id,
        "action": "settings",
        "revision": live_ds.revision,
        "name": final_name,
    });
    // Keep optional values and timeouts outside the editor's presets intact.
    let settings = &live_state["settings"];
    let mut set_field = |changed: bool, dst: &str, src: &str, val: Value| {
        if changed {
            payload[dst] = val;
        } else if let Some(raw) = settings.get(src) {
            payload[dst] = raw.clone();
        }
    };
    set_field(
        !draft.same_unload(base),
        "idle_minutes",
        "idleMinutes",
        json!(idle_minutes),
    );
    set_field(
        draft.auto_update != base.auto_update,
        "auto_update",
        "autoUpdate",
        json!(draft.auto_update),
    );
    set_field(
        draft.startup_preload != base.startup_preload,
        "startup_preload",
        "startupPreload",
        json!(draft.startup_preload),
    );
    let sched_val = if draft.same_schedule(base) {
        Value::Null
    } else {
        let days = ordered_days(&draft.schedule_days);
        let windows = if draft.schedule_enabled && !days.is_empty() {
            vec![json!({
                "days": days,
                "start": fmt_h(draft.schedule_start_hour),
                "end": fmt_h(draft.schedule_end_hour),
            })]
        } else {
            Vec::new()
        };
        json!({ "enabled": draft.schedule_enabled, "windows": windows })
    };
    set_field(
        !draft.same_schedule(base),
        "schedule",
        "schedule",
        sched_val,
    );
    let classify_rejection = |status, msg: String, fallback: DarkbloomDaemonSettings| {
        let text = msg.to_ascii_lowercase();
        let has = |terms: &[&str]| terms.iter().any(|term| text.contains(*term));
        let check_text = matches!(status, 0 | 200 | 400 | 422);
        let conflict =
            matches!(status, 409 | 412) || (check_text && has(&["revision", "conflict", "stale"]));
        if !conflict {
            let unsupported = text == "invalid action"
                || has(&[
                    "unknown action",
                    "unsupported action",
                    "unrecognized action",
                    "unimplemented",
                    "not implemented",
                    "not supported",
                ]);
            if matches!(status, 404 | 405 | 501) || (check_text && unsupported) {
                return save_unsupported();
            }
            return Err(msg);
        }
        let latest = check_cancel()
            .ok()
            .and_then(|()| read_state().ok())
            .and_then(|state| parse_daemon_settings(&state));
        Ok(SettingsApplyOutcome::Conflict {
            detail: format!(
                "Darkbloom settings revision conflict ({msg}). Click Refresh before saving."
            ),
            live_daemon_settings: latest.unwrap_or(fallback),
        })
    };
    let classify_action_error = |(state, msg): (String, String), fallback| {
        if matches!(state.as_str(), "interrupted" | "cancelled" | "canceled") {
            Err(msg)
        } else {
            classify_rejection(0, msg, fallback)
        }
    };
    let settings_state =
        |action: &Value| action_state(action, &conn.token, "Darkbloom settings update");
    let native_changed = !base.native_daemon_fields_eq(draft);
    let ack = match loopback_control_json(
        &conn,
        "POST",
        "/control/v1/actions",
        Some(&payload),
        &req.cancel,
        can_send,
    ) {
        Ok(ack) => ack,
        Err((status, _, detail)) => return classify_rejection(status, detail, live_ds),
    };
    let ack_state = match settings_state(&ack) {
        Ok(state) => state,
        Err(error) => return classify_action_error(error, live_ds),
    };
    let op_id = js(&ack, "id").unwrap_or(action_id);
    let is_async_ack = matches!(ack_state.as_str(), "running" | "queued" | "pending");
    let delays: &[u64] = if is_async_ack {
        &[0, 100, 150, 150, 200]
    } else {
        &[0]
    };
    let mut new_daemon_settings = None;
    let mut op_done = false;
    let mut revision_changed = false;
    for &delay_ms in delays {
        if delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        check_cancel()?;
        let state = match read_state() {
            Ok(state) => state,
            Err((_, "darkbloom_cancelled", message)) => return Err(message),
            Err(_) => break,
        };
        let current = parse_daemon_settings(&state);
        if let Some(op) = arr(&state, "operations")
            .iter()
            .find(|op| js(op, "id").as_deref() == Some(op_id.as_str()))
        {
            let result = match settings_state(op) {
                Ok(result) => result,
                Err(error) => return classify_action_error(error, current.unwrap_or(live_ds)),
            };
            op_done = action_succeeded(&result);
        }
        if let Some(settings) = current {
            revision_changed = settings.revision != live_ds.revision;
            new_daemon_settings = Some(settings);
        }
        if revision_changed || op_done {
            break;
        }
    }
    check_cancel()?;
    let merged = DarkbloomUiSettings::save_field_scoped_merge_with_daemon(
        dir,
        base,
        draft,
        Some(&live_ds),
        false,
        max_cap_gb,
    )
    .map_err(|error| {
        format!(
            "Submitted settings to Darkbloom (action {}), but saving local Cloak \
             settings failed: {error}. Click Refresh to sync.",
            end_truncate(&op_id, 18),
        )
    })?;
    // A completed action can precede its revision in /state. Keep stale reads off the draft.
    let waiting_for_revision = native_changed && !revision_changed;
    let pending = waiting_for_revision && !op_done && !action_succeeded(&ack_state);
    Ok(SettingsApplyOutcome::AppliedToDaemon {
        merged,
        new_daemon_settings,
        action_id: op_id,
        pending,
        pending_revision: waiting_for_revision.then_some(live_ds.revision),
    })
}

fn parse_active_operations(state: &Value, token: &str) -> Vec<DarkbloomActiveOp> {
    arr(state, "operations")
        .iter()
        .filter_map(|op| {
            let state_str = js(op, "state").unwrap_or_default().to_ascii_lowercase();
            if !matches!(state_str.as_str(), "running" | "queued" | "pending") {
                return None;
            }
            let id = js(op, "id")?;
            let action = js(op, "action").unwrap_or_else(|| "operation".into());
            let verification_url = vs(op, &["verificationUrl", "verification_url", "url"])
                .filter(|u| u.starts_with("https://"));
            let user_code = vs(op, &["userCode", "user_code", "code"])
                .map(|c| end_truncate(&scrub_conn_text(&c, token), 32));
            let message = vs(op, &["message", "phase", "detail"])
                .map(|m| end_truncate(&scrub_conn_text(&m, token), 140));
            let progress = jf(op, "progress").filter(|p| p.is_finite()).map(|p| {
                if p > 1.0 {
                    (p / 100.0).clamp(0.0, 1.0)
                } else {
                    p.clamp(0.0, 1.0)
                }
            });
            Some(DarkbloomActiveOp {
                id,
                action,
                state: state_str,
                model: vs(op, &["model", "modelId"]),
                progress,
                verification_url,
                user_code,
                message,
            })
        })
        .take(6)
        .collect()
}

/// Best-effort loopback teardown sent off the UI thread when Cloak locks, enters
/// Offline Session / Local Only / Anonymous Cloud, or hits an active QoS pause trigger.
pub(crate) fn teardown_darkbloom_for_posture_blocking(home: &Path, stop_all: bool) {
    let conn_path = home
        .join(".darkbloom")
        .join("desktop")
        .join("connection.json");
    if std::fs::symlink_metadata(&conn_path).is_err() {
        return;
    }
    let Ok(conn) = cloak_core::darkbloom_mcp::load_connection(home) else {
        return;
    };
    let cancel = AtomicBool::new(false);
    let allow = || true;
    let pause_body = json!({
        "id": Uuid::new_v4().to_string(),
        "action": "autopilot_pause",
    });
    let _ = loopback_control_json(
        &conn,
        "POST",
        "/control/v1/actions",
        Some(&pause_body),
        &cancel,
        &allow,
    );
    if stop_all {
        let stop_body = json!({
            "id": Uuid::new_v4().to_string(),
            "action": "stop",
        });
        let _ = loopback_control_json(
            &conn,
            "POST",
            "/control/v1/actions",
            Some(&stop_body),
            &cancel,
            &allow,
        );
    }
}

fn send_darkbloom_control_action_blocking(
    home: &Path,
    ctx: &DomainMcpCallContext,
    mut payload: Value,
    label: &str,
    cancel: &AtomicBool,
    can_send: &dyn Fn() -> bool,
) -> Result<(String, String, Option<String>), String> {
    if !can_send() {
        return Err(format!("{label} cancelled."));
    }
    let status = dispatch_darkbloom_mcp_tool_with_action_check(
        home,
        "cloak_darkbloom_status",
        &json!({}),
        ctx,
        can_send,
    )
    .map_err(redacted_error)?;
    if !st_run(&status) {
        return Err(
            "Darkbloom local daemon is not running on 127.0.0.1. Click Start & Connect Darkbloom."
                .into(),
        );
    }
    let pid = daemon_pid(&status).ok_or("Darkbloom status missing live daemon PID.")?;
    let conn = load_verified_loopback_conn(home, pid).map_err(redacted_error)?;
    let action_id = Uuid::new_v4().to_string();
    if let Some(obj) = payload.as_object_mut() {
        obj.entry("id".to_owned())
            .or_insert_with(|| Value::String(action_id.clone()));
    }
    let ack = loopback_control_json(
        &conn,
        "POST",
        "/control/v1/actions",
        Some(&payload),
        cancel,
        can_send,
    )
    .map_err(redacted_error)?;
    let state = action_state(&ack, &conn.token, label).map_err(|(_, msg)| msg)?;
    let op_id = js(&ack, "id").unwrap_or(action_id);
    let verify_url = vs(&ack, &["verificationUrl", "verification_url", "url"])
        .filter(|u| u.starts_with("https://"));
    Ok((op_id, state, verify_url))
}

fn current_hour_in_quiet_window(start: u8, end: u8) -> bool {
    let now = chrono::Local::now().hour() as u8;
    if start == end {
        return false;
    }
    if start < end {
        now >= start && now < end
    } else {
        now >= start || now < end
    }
}

fn evaluate_active_qos_pause(
    settings: &DarkbloomUiSettings,
    host_power: &HostPowerThermal,
    tel: &DarkbloomTelemetry,
    fg: Option<&(&'static str, String)>,
) -> Option<String> {
    if let Some((kind, detail)) = fg {
        return Some(format!("Foreground preemption: {kind} ({detail})"));
    }
    if settings.pause_on_battery && (host_power.on_battery || host_power.low_power_mode) {
        let why = pick(
            host_power.low_power_mode,
            "Low Power Mode active",
            "Mac running on battery power",
        );
        return Some(format!("Auto-paused: {why}"));
    }
    let daemon_hot = tel
        .hardware
        .as_ref()
        .and_then(|h| js(obj(obj(h, "sample"), "thermal"), "state"))
        .is_some_and(|st| matches!(st.to_ascii_lowercase().as_str(), "serious" | "critical"));
    if settings.pause_on_high_thermal && (host_power.thermal_high || daemon_hot) {
        return Some("Auto-paused: macOS thermal pressure is elevated".into());
    }
    if settings.quiet_hours_enabled
        && current_hour_in_quiet_window(settings.quiet_start_hour, settings.quiet_end_hour)
    {
        return Some(format!(
            "Auto-paused: Quiet Hours ({}–{})",
            fmt_h(settings.quiet_start_hour),
            fmt_h(settings.quiet_end_hour)
        ));
    }
    None
}

pub(crate) fn fetch_darkbloom_snapshot_blocking(
    home: &Path,
    ctx: &DomainMcpCallContext,
    win_30d: bool,
    cancel: &AtomicBool,
    can_send: &dyn Fn() -> bool,
    pending_op: Option<&(String, String)>,
) -> DarkbloomProbeOutcome {
    let mut outcome = DarkbloomProbeOutcome {
        telemetry: DarkbloomTelemetry::default(),
        daemon_settings: None,
        active_operations: Vec::new(),
        host_power: sample_host_power_thermal(),
        op_result: None,
        err: None,
        timestamp: chrono::Local::now().format("%H:%M:%S").to_string(),
    };
    let stopped = || !can_send();
    if stopped() {
        return outcome;
    }
    let call = |tool, args: Value| {
        dispatch_darkbloom_mcp_tool_with_action_check(home, tool, &args, ctx, can_send)
    };
    let status = match call("cloak_darkbloom_status", json!({})) {
        Ok(status) => status,
        Err((code, kind, detail)) => {
            outcome.err = Some((code, kind.into(), redact_diagnostic_text(&detail)));
            return outcome;
        }
    };
    let mut telemetry = DarkbloomTelemetry {
        pin_budget_gb: st_pin(&status),
        ..Default::default()
    };
    if !st_run(&status) || stopped() {
        telemetry.status = Some(status);
        outcome.telemetry = telemetry;
        return outcome;
    }
    let daemon_settings = daemon_pid(&status)
        .and_then(|pid| load_verified_loopback_conn(home, pid).ok())
        .and_then(|conn| {
            let state = read_daemon_state(&conn, cancel, can_send).ok()?;
            outcome.active_operations = parse_active_operations(&state, &conn.token);
            if let Some((label, id)) = pending_op
                && let Some(op) = arr(&state, "operations")
                    .iter()
                    .find(|op| js(op, "id").as_ref() == Some(id))
            {
                outcome.op_result = match action_state(op, &conn.token, label) {
                    Err((_, message)) => Some(Err(message)),
                    Ok(state) if action_succeeded(&state) => Some(Ok(())),
                    _ => None,
                };
            }
            parse_daemon_settings(&state)
        });
    if stopped() {
        return outcome;
    }
    let read = |tool, args, error: &mut Option<String>| {
        call(tool, args)
            .map_err(|err| *error = Some(redacted_error(err)))
            .ok()
    };
    let daemon = obj(&status, "daemon");
    let network = jb(&status, "networkServingAllowed")
        && !ctx.offline_session_enforced
        && ctx.security_profile == Some(SecurityProfile::PrivateCloud);
    let args = json!({ "onlyDownloaded": false, "includeNetworkEarnings": network });
    if let Some(data) = read("cloak_darkbloom_models", args, &mut telemetry.models_error) {
        let (models, budget) = parse_models(&data, obj(daemon, "autopilot"), network);
        telemetry.models = models;
        telemetry.pin_budget_gb = budget.or(telemetry.pin_budget_gb);
    }
    if stopped() {
        return outcome;
    }
    let args = json!({ "includeCooling": true });
    if let Some(data) = read(
        "cloak_darkbloom_hardware",
        args,
        &mut telemetry.hardware_error,
    ) {
        let object = |key: &str| data.get(key).filter(|value| value.is_object()).cloned();
        telemetry.hardware = object("hardware");
        telemetry.cooling = object("cooling");
    }
    if stopped() {
        return outcome;
    }
    if network && jb(daemon, "linked") {
        let args = json!({ "window": pick(win_30d, "30d", "7d"), "includeHistory": true });
        telemetry.earnings = read(
            "cloak_darkbloom_earnings",
            args,
            &mut telemetry.earnings_error,
        );
    }
    telemetry.status = Some(status);
    outcome.telemetry = telemetry;
    outcome.daemon_settings = daemon_settings;
    outcome
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
fn build_break_ui_preview(_: BreakUiMode, _: bool, _: bool) -> DarkbloomTelemetry {
    DarkbloomTelemetry::default()
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
const PREVIEW_SEED: &str = concat!(
    r#"{"st":{"installed":true,"daemonRunning":true,"networkServingAllowed":true,"#,
    r#""daemon":{"pid":42420,"version":"0.11.5","state":"running","linked":true,"#,
    r#""providerStatus":"online","providerName":"studio-mac","#,
    r#""endpointBaseUrl":"http://127.0.0.1:41234/v1","#,
    r#""memory":{"totalGb":128,"pinBudgetGb":96,"activeGb":18.4},"#,
    r#""autopilot":{"enabled":true,"paused":false,"phase":"serving","#,
    r#""selected":["qwen3-0","qwen3-1"],"pinned":["qwen3-0"]},"#,
    r#""activeModels":[{"displayName":"Preview MLX #1","serving":true}],"#,
    r#""activity":{"requests":142,"processedOutputTokens":420000,"cachedInputTokens":88000,"#,
    r#""earningsMicroUsd":4250000,"models":[{"running":2,"waiting":0}]},"#,
    r#""metrics":{"tokensPerSecond":64.8,"uptimeSeconds":7200}},"#,
    r#""actionGraph":{"stage":"earning","downloadedModelCount":2,"eligibleModelCount":2}},"#,
    r#""hw":{"topology":{"chip":"Apple M4 Max","gpu":{"cores":40,"maxMhz":1578},"#,
    r#""memory":{"totalGb":128},"ane":{"present":true}},"#,
    r#""sample":{"gpu":{"utilization":0.42,"providerShare":0.38,"memoryInUseGb":18.4,"#,
    r#""powerW":26.5,"frequencyMhz":1398},"memory":{"bandwidthGbps":284,"usedGb":41.2,"#,
    r#""wiredGb":22,"pressure":"normal"},"cpu":{"load":[0.18,0.18]},"#,
    r#""ane":{"active":0.05,"powerW":0.4},"thermal":{"state":"nominal"},"provider":{"running":true}}},"#,
    r#""cool":{"supported":true,"mode":"auto","enabled":false,"temperature":54,"#,
    r#""fans":[{"name":"Main Fan","rpm":1350,"maxRpm":5600}]},"#,
    r#""earn":{"window":"7d","cloud":{"linked":true,"balanceMicroUsd":12450000,"#,
    r#""weekMicroUsd":4250000,"lifetimeMicroUsd":48900000,"localDayMicroUsd":1150000,"#,
    r#""settledRecords":84,"machines":[{"name":"Studio Mac","chip":"Apple M4 Max","#,
    r#""status":"online","models":["qwen3"],"dayMicroUsd":1150000,"requests24h":39}]},"#,
    r#""insights":{"totals":{"totalMicroUsd":4250000,"jobs":84,"promptTokens":920000,"#,
    r#""completionTokens":420000},"days":[{"date":"2026-12-16","totalMicroUsd":1150000,"#,
    r#""jobs":19,"promptTokens":210000,"completionTokens":95000}]},"#,
    r#""requestHistory":{"records":[{"model":"qwen3-8b","outcome":"settled","#,
    r#""inputTokens":1240,"outputTokens":480,"durationMs":1420,"earningsMicroUsd":4200}]}}}"#
);

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
fn build_break_ui_preview(mode: BreakUiMode, net_ok: bool, win_30d: bool) -> DarkbloomTelemetry {
    if mode == BreakUiMode::Empty {
        let st =
            json!({ "installed": true, "daemonRunning": false, "networkServingAllowed": net_ok });
        return DarkbloomTelemetry {
            status: Some(st),
            ..Default::default()
        };
    }
    let mut r: Value = serde_json::from_str(PREVIEW_SEED).unwrap_or(Value::Null);
    let w = mode == BreakUiMode::WorstCase;
    let n = match mode {
        BreakUiMode::Huge => 30,
        BreakUiMode::One => 1,
        _ => 2,
    };
    let big = pick(w, 999_999_990_000u64, 4_250_000);
    r["st"]["networkServingAllowed"] = json!(net_ok);
    r["st"]["actionGraph"]["stage"] = json!(pick(net_ok, "earning", "serving_local"));
    r["st"]["actionGraph"]["downloadedModelCount"] = json!(2.min(n));
    r["st"]["actionGraph"]["eligibleModelCount"] = json!(n.min(20));
    r["earn"]["window"] = json!(pick(win_30d, "30d", "7d"));
    if w {
        r["st"]["daemon"]["providerName"] = json!(format!("{WORST_NAME} <b>raw</b>"));
        r["st"]["daemon"]["activity"]["requests"] = json!(9_999_999u64);
        r["st"]["daemon"]["activity"]["earningsMicroUsd"] = json!(big);
        r["hw"]["topology"]["chip"] = json!(format!("Apple M4 Ultra · {WORST_NAME}"));
        r["hw"]["sample"]["gpu"]["utilization"] = json!(1.0);
        r["cool"]["temperature"] = json!(94.5);
        r["cool"]["fans"][0]["rpm"] = json!(5400.0);
        r["earn"]["cloud"]["balanceMicroUsd"] = json!(big);
        r["earn"]["cloud"]["machines"][0]["name"] = json!(WORST_NAME);
    }
    let med = pick(w, big, 1_850_000);
    let (mut ms, mut em) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        let long_id = "mlx-community/UnbreakableSuperLongModelId-0123456789-4bit";
        let id = pick(w && i == 0, long_id.into(), format!("qwen3-{i}"));
        let nm = pick(
            w && i == 0,
            format!("{WORST_CJK_RTL} · Qwen3"),
            format!("Preview MLX #{}", i + 1),
        );
        ms.push(json!({
            "id": id, "displayName": nm, "sizeGb": 8.2 + i as f64, "memoryGb": 10.0 + i as f64,
            "quantization": "4-bit", "contextLength": 131072, "downloaded": i < 2,
            "serving": i == 0, "loaded": i == 0, "eligible": i < 20, "network": true
        }));
        em.push(json!({ "id": id, "byChip": [{ "chip": "Apple M4 Max", "medianMicroUsdPerMachineDay": med }] }));
    }
    let cat = json!({ "pinBudgetGb": 96.0, "chip": "Apple M4 Max", "models": ms, "networkEarnings": { "models": em } });
    let ap = obj(obj(&r["st"], "daemon"), "autopilot");
    let (models, pin_budget_gb) = parse_models(&cat, ap, net_ok);
    DarkbloomTelemetry {
        status: Some(r["st"].take()),
        models,
        pin_budget_gb,
        hardware: Some(r["hw"].take()),
        cooling: Some(r["cool"].take()),
        earnings: net_ok.then(|| r["earn"].take()),
        ..Default::default()
    }
}

fn cloud_on(s: &ServiceSnapshot) -> bool {
    !s.offline_session_enforced && s.security_profile == SecurityProfile::PrivateCloud
}
pub(crate) fn probe_darkbloom_running_blocking(
    dir: &Path,
    home: &Path,
    ctx: &DomainMcpCallContext,
) -> bool {
    let conn_path = home
        .join(".darkbloom")
        .join("desktop")
        .join("connection.json");
    if std::fs::symlink_metadata(&conn_path).is_err() {
        return false;
    }
    dispatch_darkbloom_mcp_tool(dir, home, "cloak_darkbloom_status", &json!({}), ctx).is_ok_and(
        |st| {
            matches!(
                evaluate_darkbloom_lease(Some(&st), None, None, false, None).kind,
                LeaseKind::Running(_)
            )
        },
    )
}
fn pause_copy(s: &AppSession) -> (&'static str, &'static str) {
    if s.locked {
        (
            "Session locked",
            "Unlock Cloak to inspect Darkbloom or change controls.",
        )
    } else if s.offline_session_enforced {
        (
            "Offline Session active",
            "Cloak cannot request earnings data during an Offline Session.",
        )
    } else if s.security_profile == SecurityProfile::LocalOnly {
        (
            "Local only blocks earnings data",
            "Switch to Cloud allowed in Settings to check earnings.",
        )
    } else {
        (
            "Anonymous only blocks earnings data",
            "Switch to Cloud allowed in Settings to check earnings.",
        )
    }
}
fn sec(ix: usize, rows: impl IntoIterator<Item = AnyElement>, cx: &App) -> Div {
    let (id, t, s) = split3(SECS[ix]);
    action_group(id, t, (!s.is_empty()).then(|| s.into()), rows, cx)
}
fn info_row(copy: &'static str, cx: &App) -> AnyElement {
    let (title, detail, value) = split3(copy);
    kv_sub(title, detail, value, cx)
}
fn db_warning(title: &'static str, detail: impl Into<SharedString>, cx: &App) -> Div {
    banner(T::SecurityOrange, title, detail, cx)
}
fn db_heading(title: &'static str, detail: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .items_center()
        .gap_2()
        .child(brand_logo(BrandLogo::Darkbloom, 18.0, cx.theme().is_dark()))
        .child(section_sub(title, detail, cx))
}
fn act_banner(
    id: &'static str,
    tone: T,
    t: impl Into<SharedString>,
    d: impl Into<SharedString>,
    act: Option<AnyElement>,
    cx: &App,
) -> Stateful<Div> {
    action_banner(id, tone, t, Some(d.into()), act, cx)
}
fn card1(
    id: &'static str,
    t: &str,
    d: impl Into<SharedString>,
    act: AnyElement,
    cx: &App,
) -> Stateful<Div> {
    grouped_rows(id, [row_sub(t, d, act, cx)], cx)
}
fn db_btn(cmd: C, st: B, dis: bool, cx: &mut Cx) -> AnyElement {
    let (id, lbl) = cmd.id_lbl();
    let on = cx.listener(move |this, _, w, cx| this.exec_db_cmd(cmd.clone(), w, cx));
    btn(format!("darkbloom-{id}"), lbl, st, dis, on).into_any_element()
}
fn db_g(c: C, cx: &mut Cx) -> AnyElement {
    db_btn(c, B::Ghost, false, cx)
}
fn db_b(c: C, dis: bool, cx: &mut Cx) -> AnyElement {
    db_btn(c, B::Ghost, dis, cx)
}
fn db_p(c: C, dis: bool, cx: &mut Cx) -> AnyElement {
    db_btn(c, B::Primary, dis, cx)
}
fn db_s(c: C, on: bool, dis: bool, cx: &mut Cx) -> AnyElement {
    db_btn(c, pick(on, B::Primary, B::Ghost), dis, cx)
}

impl WorkWorkbenchView {
    fn exec_db_cmd(&mut self, cmd: C, w: &mut Window, cx: &mut Cx) {
        match cmd {
            C::Refresh(_, _) => self.refresh_darkbloom_state(cx),
            C::Tab(_, t) => {
                self.darkbloom.sub_tab = t;
                cx.notify();
            }
            C::Settings(_) => {
                let offline = self.session.read(cx).offline_session_enforced;
                self.open_global_settings(cloud_settings_anchor(offline), w, cx);
            }
            C::LocalModels(_) => {
                if let Some(ws) = self.workspace.upgrade() {
                    let (t, r) = ("Work → Darkbloom", "cloak://work/darkbloom");
                    ws.update(cx, |ws, cx| ws.open_local_models_with_return(t, r, w, cx));
                }
            }
            C::Funds => {
                if let Some(ws) = self.workspace.upgrade() {
                    let sp = CloakSphere::PrivateFunds;
                    ws.update(cx, |ws, cx| ws.select_sphere(sp, w, cx));
                }
            }
            C::WorkTab(tab) => self.select_tab(tab, w, cx),
            C::Mode(m) => self.select_darkbloom_serving_mode(m, cx),
            C::Confirm(_) => self.confirm_darkbloom_action(cx),
            C::Cancel => {
                self.darkbloom.pending_confirm = None;
                cx.notify();
            }
            C::Ap(op) => self.run_darkbloom_autopilot(op, cx),
            C::Pin(_, id, p) => {
                let op = if p { ApOp::Unpin(id) } else { ApOp::Pin(id) };
                self.run_darkbloom_autopilot(op, cx);
            }
            C::Validate(_, id, _) => self.run_darkbloom_switch_model(id, true, cx),
            C::Switch(_, id, nm) => self.request_darkbloom_switch_model(id, nm, cx),
            C::DownloadModel(_, id) => self.run_darkbloom_download_model(id, cx),
            C::RemoveModel(_, id, name) => self.request_darkbloom_remove_model(id, name, cx),
            C::CancelOp(_, op_id) => self.run_darkbloom_cancel_op(op_id, cx),
            C::InstallVerified(_) => self.request_darkbloom_install_verified(cx),
            C::EnsureDaemon(_) => self.run_darkbloom_ensure_daemon(cx),
            C::LinkAccount(_) => self.run_darkbloom_link_account(false, cx),
            C::AccountSignIn(_) => self.run_darkbloom_link_account(true, cx),
            C::EnableAutopilot => self.run_darkbloom_enable_autopilot(cx),
            C::OpenDynamicUrl(_, url) => self.request_darkbloom_dynamic_url(url, cx),
            C::Docs(_) => self.request_darkbloom_external_url(DOCS_URL, cx),
            C::Console => self.request_darkbloom_external_url(CONSOLE_URL, cx),
            C::Copy(tag, val) => {
                let a = format!("Copied loopback endpoint: {val}");
                let b = format!("Copied {val} to clipboard.");
                cx.write_to_clipboard(ClipboardItem::new_string(val));
                self.darkbloom.pending_confirm = None;
                self.succeed(pick(tag == 2, a, b), cx);
            }
            C::Day(d) => self.mutate_db("Updated Serving Schedule days.", |s| s.toggle_day(d), cx),
            C::Hour(q, st, d) => {
                let m = pick(q, "Updated Quiet Hours.", "Updated Serving Window.");
                self.mutate_db(m, |s| s.step_hour(q, st, d), cx);
            }
            C::Ram(iu, d) => {
                let cap = self.darkbloom.max_ram_cap_gb();
                self.mutate_db_fn(move |s| s.step_ram(iu, d, cap), cx);
            }
            C::Reset => {
                self.darkbloom.pending_confirm = None;
                let m = "Reset Darkbloom draft controls & limits to defaults.";
                self.mutate_db(m, |s| *s = Default::default(), cx);
            }
            C::DiscardDraft(_) => self.discard_darkbloom_draft(cx),
            C::SaveToDaemon(_, _) => self.save_darkbloom_settings_to_daemon(cx),
            C::SaveLocalOnly => self.save_darkbloom_settings_locally(cx),
        }
    }

    pub(crate) fn detect_fg_preemption(&self) -> Option<(&'static str, String)> {
        let ws = self.service.workspace_agent_snapshot();
        let routes = self.service.workspace_route_catalog();
        if let Some(t) = &ws.active_thread
            && t.run_state.is_active()
            && !t.locked_route.as_ref().is_some_and(|r| r.is_cloud)
            && !routes
                .iter()
                .any(|r| r.route_id == t.selected_route_id && r.is_cloud)
        {
            let d = format!("{} ({})", t.selected_model, t.run_state.label());
            return Some(("Foreground Local Chat", d));
        }
        if let Some(m) = ws.local_models.iter().find(|m| m.running) {
            let mem = pick(
                m.total_bytes > 0,
                format_bytes(m.total_bytes),
                "active".into(),
            );
            return Some((
                "Local AI Runtime",
                format!("{} resident ({mem})", m.display_name),
            ));
        }
        if let Some(p) = self.service.active_prover_lease() {
            let dr = pick(p.stop_pending, ", draining", "");
            let d = format!("Prover {} (#{}{dr})", p.job_id, p.lease_id);
            return Some(("MemoryGovernor Prover Lease", d));
        }
        let b = self.darkbloom.active_local_benchmark.as_ref()?;
        Some(("Local → Models Benchmark", b.clone()))
    }

    pub(crate) fn live_darkbloom_lease_state(&self) -> DarkbloomLease {
        let (pre, db) = (self.detect_fg_preemption(), &self.darkbloom);
        let st = db.telemetry.status.as_ref();
        let ce = db.connection_error.as_ref();
        let sr = db.stale_reason.as_deref();
        evaluate_darkbloom_lease(st, ce, sr, db.had_previous_snapshot, pre.as_ref())
    }

    fn db_host_visible(&self) -> bool {
        let host = is_apple_silicon_host(&self.service.platform_capabilities());
        self.is_visible && self.active_tab == WorkTabId::Darkbloom && host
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
        let model = self
            .darkbloom
            .telemetry
            .models
            .iter()
            .find(|model| model.id == id);
        match model.filter(|model| model.downloaded) {
            None => Err(format!("Model '{id}' is not downloaded on this Mac.")),
            Some(model) if model.serving => Err(format!("Model '{id}' is already serving.")),
            Some(model) if !model.eligible => {
                Err(format!("Model '{id}' exceeds the current RAM limit."))
            }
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
        let service = self.service.clone();
        let cap = WorkPosture::from_snapshot(snap);
        let flag = Arc::clone(cancel);
        Arc::new(move || {
            if !service
                .snapshot()
                .is_ok_and(|live| WorkPosture::from_snapshot(&live).same_network_posture(cap))
            {
                // A later successful snapshot must not restart a cancelled chain.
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
            self.darkbloom.active_validate_id = None;
            self.darkbloom.saving_settings_draft_rev = None;
        }
        let g = self.darkbloom.slot(ctrl).cancel();
        let cap = WorkPosture::from_snapshot(snap);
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
                    this.darkbloom.active_validate_id = None;
                    this.darkbloom.saving_settings_draft_rev = None;
                }
                let live = this
                    .service
                    .snapshot()
                    .ok()
                    .is_some_and(|l| WorkPosture::from_snapshot(&l).same_network_posture(cap));
                let ok = this.is_visible
                    && this.active_tab == WorkTabId::Darkbloom
                    && this.break_ui_mode(cx) == BreakUiMode::Normal
                    && live;
                if !ok {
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
        let msg = "Unlock Cloak before inspecting local Darkbloom service.";
        let Some(snap) = self.snapshot_or_fail(cx) else {
            return;
        };
        if snap.locked {
            self.live_dots.clear();
            self.darkbloom.cancel_in_flight();
            self.darkbloom.clear_cached_telemetry();
            self.darkbloom.stale_reason = Some("Session locked — unlock Cloak first.".into());
            self.sync_tab_rows(WorkTabId::Darkbloom, cx);
            return self.fail(msg, cx);
        }
        let Some(data) = self.data_dir() else {
            return self.fail("Profile data directory is unavailable.", cx);
        };
        let home = self.user_home_dir(&data);
        let ctx = self.darkbloom_mcp_ctx(&AppSession::from_snapshot(&snap));
        self.darkbloom.auto_refresh_done = true;
        let cancel = Arc::new(AtomicBool::new(false));
        let (cw, win) = (Arc::clone(&cancel), self.darkbloom.insights_30d);
        let can_send = self.db_can_send(&snap, &cancel);
        let pending_op = self.darkbloom.pending_op.clone();
        let probed_op_id = pending_op.as_ref().map(|(_, id)| id.clone());
        let work = move || {
            fetch_darkbloom_snapshot_blocking(
                &home,
                &ctx,
                win,
                &cw,
                can_send.as_ref(),
                pending_op.as_ref(),
            )
        };
        let done = move |this: &mut Self, out: Option<DarkbloomProbeOutcome>, cx: &mut Cx| {
            match out {
                Some(mut o) => {
                    let result = o.op_result.take();
                    this.darkbloom.apply_outcome(o);
                    let same_op = this.darkbloom.pending_op.as_ref().map(|(_, id)| id)
                        == probed_op_id.as_ref();
                    if let Some(result) = result
                        && same_op
                        && let Some((label, id)) = this.darkbloom.pending_op.take()
                    {
                        match result {
                            Ok(()) => this.db_success(
                                &label,
                                format!("{label} completed (action {id})."),
                                false,
                                cx,
                            ),
                            Err(error) => this.db_error(
                                &format!("{label} Failed"),
                                format!("Action {id}. {error}"),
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
                let qos_reason = evaluate_active_qos_pause(
                    &this.darkbloom.applied_settings,
                    &this.darkbloom.host_power,
                    &this.darkbloom.telemetry,
                    fg.as_ref(),
                );
                let serving_now = matches!(lease.kind, LeaseKind::Running(_));
                if let Some(reason) = qos_reason {
                    this.darkbloom.active_qos_pause = Some(reason.clone());
                    if serving_now
                        && !this.darkbloom.qos_pause_sent
                        && !this.service.is_fixture_mode()
                        && let Some(dir) = this.data_dir()
                    {
                        this.darkbloom.qos_pause_sent = true;
                        let home_dir = this.user_home_dir(&dir);
                        let stop_all = fg.is_some();
                        this.service
                            .runtime_bridge()
                            .handle()
                            .spawn_blocking(move || {
                                teardown_darkbloom_for_posture_blocking(&home_dir, stop_all);
                            });
                        this.darkbloom.last_control_note = Some((
                            true,
                            "QoS Auto-Pause".into(),
                            format!("{reason} — sent pause to Darkbloom."),
                        ));
                    }
                } else {
                    this.darkbloom.active_qos_pause = None;
                    this.darkbloom.qos_pause_sent = false;
                }
            }
            this.sync_tab_rows(WorkTabId::Darkbloom, cx);
            cx.notify();
        };
        self.spawn_db_slot(false, &snap, cancel, work, done, cx);
    }

    fn dispatch_db_mcp(
        &mut self,
        snap: &ServiceSnapshot,
        (head, tool, refresh): (&'static str, &'static str, bool),
        (home, ctx, args): (PathBuf, DomainMcpCallContext, Value),
        fmt_ok: impl FnOnce(Value, &str) -> String + 'static,
        cx: &mut Cx,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        let can_send = self.db_can_send(snap, &cancel);
        let work = move || {
            dispatch_darkbloom_mcp_tool_with_action_check(
                &home,
                tool,
                &args,
                &ctx,
                can_send.as_ref(),
            )
            .map_err(redacted_error)
        };
        let done =
            move |view: &mut Self, result: Option<Result<Value, String>>, cx: &mut Cx| match result
            {
                Some(Ok(v)) => {
                    let ack = obj(&v, "ack");
                    let aid = js(ack, "id").unwrap_or_else(|| text_or(&v, "actionId", "accepted"));
                    if refresh {
                        let state = match action_state(ack, "", head) {
                            Ok(state) => state,
                            Err((_, error)) => {
                                return view.db_error(&format!("{head} Failed"), error, cx);
                            }
                        };
                        view.darkbloom.pending_op =
                            (!action_succeeded(&state)).then(|| (head.into(), aid.clone()));
                    }
                    view.db_success(head, fmt_ok(v, &aid), refresh, cx);
                }
                Some(Err(error)) => view.db_error(&format!("{head} Failed"), error, cx),
                None => view.db_stopped(head, cx),
            };
        self.spawn_db_slot(true, snap, cancel, work, done, cx);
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
        let lk = "Unlock Cloak before changing Darkbloom controls.";
        if self.unlocked_snapshot(lk, cx).is_none() {
            return;
        }
        let mut next = self.darkbloom.settings.clone();
        let msg = f(&mut next);
        let cap = self.darkbloom.settings_ram_cap_gb();
        self.darkbloom.settings = next.sanitized(cap);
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
        let lk = "Unlock Cloak before discarding Darkbloom draft changes.";
        if self.unlocked_snapshot(lk, cx).is_none() {
            return;
        }
        self.darkbloom.pending_confirm = None;
        let mut settings = self.darkbloom.applied_settings.clone();
        self.darkbloom.merge_daemon_settings(&mut settings);
        self.darkbloom.replace_draft(settings);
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
        let (base, draft) = (&self.darkbloom.applied_settings, &self.darkbloom.settings);
        let Some(dir) = self.data_dir() else {
            return self.fail("Profile data directory is unavailable.", cx);
        };
        let cap = self.darkbloom.settings_ram_cap_gb();
        let pending = self.darkbloom.pending_settings_sync_from_rev.is_some();
        let daemon = self.darkbloom.daemon_settings.as_ref().filter(|_| !pending);
        match DarkbloomUiSettings::save_field_scoped_merge_with_daemon(
            &dir, base, draft, daemon, pending, cap,
        ) {
            Ok(merged) => {
                let submitted = self.darkbloom.pending_settings_sync_from_rev.take();
                self.darkbloom.replace_draft(merged);
                self.darkbloom.pending_settings_sync_from_rev = submitted;
                let msg = "Saved on this Mac. Darkbloom settings are unchanged.";
                self.db_success("Settings Saved Locally", msg.into(), false, cx);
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
        if let Some(conflict) = &self.darkbloom.settings_apply_conflict {
            return self.fail(conflict.clone(), cx);
        }
        if self.darkbloom.needs_cloud_for_save(&snap) {
            return self.fail(EARN_REQUIRES_CLOUD, cx);
        }
        let db = &self.darkbloom;
        if db.settings.native_daemon_fields_eq(&db.applied_settings) {
            return self.save_darkbloom_settings_locally(cx);
        }
        let submitted_draft_rev = db.draft_revision;
        let cancel = Arc::new(AtomicBool::new(false));
        let request = SettingsApplyRequest {
            dir: data,
            home,
            ctx,
            base: db.applied_settings.clone(),
            draft: db.settings.clone(),
            expected_rev: db.synced_settings_revision.clone(),
            known_name: db
                .daemon_settings
                .as_ref()
                .and_then(|settings| settings.name.clone()),
            max_cap_gb: db.settings_ram_cap_gb(),
            cancel: Arc::clone(&cancel),
            can_send: self.db_can_send(&snap, &cancel),
        };
        let work = move || apply_darkbloom_settings_blocking(request);
        self.spawn_db_slot(true, &snap, cancel, work, move |this, result, cx| {
            use SettingsApplyOutcome::{AppliedToDaemon, Conflict, SavedLocallyUnsupported};
            let db = &mut this.darkbloom;
            let (merged, title, message, refresh) = match result {
                Some(Ok(AppliedToDaemon { merged, new_daemon_settings, action_id, pending, pending_revision })) => {
                    db.pending_settings_sync_from_rev = pending_revision.map(|revision| (revision, Instant::now()));
                    if let Some(settings) = new_daemon_settings {
                        db.synced_settings_revision = Some(settings.revision.clone());
                        db.daemon_settings = Some(settings);
                    }
                    let action = end_truncate(&action_id, 18);
                    let (title, message) = if pending {
                        ("Submitted to Darkbloom", format!(
                            "Submitted supported settings to Darkbloom (action {action}). Refresh to confirm."
                        ))
                    } else {
                        ("Saved supported settings to Darkbloom", format!(
                            "Action {action}. Serving mode, handoff, limits and pauses stay local to Cloak."
                        ))
                    };
                    (merged, title, message, true)
                }
                Some(Ok(SavedLocallyUnsupported { merged })) => {
                    db.pending_settings_sync_from_rev = None;
                    (merged, "Settings Saved Locally", UNSUPPORTED_APPLY_MSG.into(), false)
                }
                Some(Ok(Conflict { detail, live_daemon_settings })) => {
                    db.daemon_settings = Some(live_daemon_settings);
                    db.settings_apply_conflict = Some(detail.clone());
                    return this.db_error("Settings Revision Conflict", detail, cx);
                }
                Some(Err(error)) => return this.db_error("Save to Darkbloom Failed", error, cx),
                None => return this.db_stopped("Save to Darkbloom", cx),
            };
            db.settings_apply_conflict = None;
            if db.draft_revision == submitted_draft_rev {
                db.settings = merged.clone();
            }
            db.applied_settings = merged;
            this.db_success(title, message, refresh, cx);
        }, cx);
        self.darkbloom.saving_settings_draft_rev = Some(submitted_draft_rev);
    }

    fn select_darkbloom_serving_mode(&mut self, target: DarkbloomServingMode, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        let lk = "Unlock Cloak before changing Serving Mode.";
        let Some(snap) = self.unlocked_snapshot(lk, cx) else {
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
        let lbl = target.label();
        let msg = format!("Serving Mode set to {lbl}.");
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            return self.mutate_db(msg, |s| s.serving_mode = target, cx);
        }
        self.mutate_db(msg, |s| s.serving_mode = target, cx);
        if let Some(dir) = self.data_dir() {
            let cap = self.darkbloom.settings_ram_cap_gb();
            let base = self.darkbloom.applied_settings.clone();
            let mut next_saved = base.clone();
            next_saved.serving_mode = target;
            if let Ok(merged) =
                DarkbloomUiSettings::save_field_scoped_merge(&dir, &base, &next_saved, cap)
            {
                self.darkbloom.applied_settings.serving_mode = merged.serving_mode;
            }
        }
        if !self.darkbloom.is_live_connected() {
            return;
        }
        match target {
            DarkbloomServingMode::Off => {
                let Some((snap, _, home, ctx)) =
                    self.db_ready("Unlock Cloak before stopping Darkbloom.", cx)
                else {
                    return;
                };
                let cancel = Arc::new(AtomicBool::new(false));
                let can_send = self.db_can_send(&snap, &cancel);
                let cw = Arc::clone(&cancel);
                let work = move || {
                    let _ = send_darkbloom_control_action_blocking(
                        &home,
                        &ctx,
                        json!({ "action": "autopilot_pause" }),
                        "Pause Autopilot",
                        &cw,
                        can_send.as_ref(),
                    );
                    send_darkbloom_control_action_blocking(
                        &home,
                        &ctx,
                        json!({ "action": "stop" }),
                        "Stop Serving",
                        &cw,
                        can_send.as_ref(),
                    )
                };
                self.spawn_db_slot(
                    true,
                    &snap,
                    cancel,
                    work,
                    |this, res, cx| match res {
                        Some(Ok((aid, _, _))) => this.db_success(
                            "Serving Stopped",
                            format!("Paused Autopilot and stopped serving (action {aid})."),
                            true,
                            cx,
                        ),
                        Some(Err(err)) => this.db_error("Stop Serving Failed", err, cx),
                        None => this.db_stopped("Stop Serving", cx),
                    },
                    cx,
                );
            }
            DarkbloomServingMode::Local => {
                let ap_on = self.darkbloom.telemetry.status.as_ref().is_some_and(|st| {
                    jb(obj(obj(st, "daemon"), "autopilot"), "enabled")
                        && !jb(obj(obj(st, "daemon"), "autopilot"), "paused")
                });
                if ap_on {
                    self.run_darkbloom_autopilot(ApOp::Pause, cx);
                } else {
                    let serving_any = self.darkbloom.telemetry.models.iter().any(|m| m.serving);
                    if !serving_any
                        && let Some(first) = self
                            .darkbloom
                            .telemetry
                            .models
                            .iter()
                            .find(|m| m.downloaded && m.eligible)
                            .map(|m| m.id.clone())
                    {
                        self.run_darkbloom_switch_model(first, false, cx);
                    }
                }
            }
            DarkbloomServingMode::Earn => {
                let ap = self
                    .darkbloom
                    .telemetry
                    .status
                    .as_ref()
                    .map(|st| obj(obj(st, "daemon"), "autopilot"));
                let ap_enabled = ap.is_some_and(|a| jb(a, "enabled"));
                let ap_paused = ap.is_some_and(|a| jb(a, "paused"));
                if ap_enabled && ap_paused {
                    self.run_darkbloom_autopilot(ApOp::Resume, cx);
                } else if !ap_enabled {
                    self.run_darkbloom_enable_autopilot(cx);
                }
            }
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
        let lk = "Unlock Cloak before running Darkbloom actions.";
        let Some((snap, _, home, ctx)) = self.db_ready(lk, cx) else {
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
        let cancel = Arc::new(AtomicBool::new(false));
        let can_send = self.db_can_send(&snap, &cancel);
        let cw = Arc::clone(&cancel);
        let work = move || {
            send_darkbloom_control_action_blocking(
                &home,
                &ctx,
                payload,
                head,
                &cw,
                can_send.as_ref(),
            )
        };
        self.spawn_db_slot(
            true,
            &snap,
            cancel,
            work,
            move |this, res, cx| match res {
                Some(Ok((aid, state, verify_url))) => {
                    if !action_succeeded(&state) {
                        this.darkbloom.pending_op = Some((head.into(), aid.clone()));
                    }
                    let extra = verify_url
                        .map(|u| format!(" Verification link ready: {u}"))
                        .unwrap_or_default();
                    this.db_success(
                        head,
                        format!("{head} submitted (action {aid}).{extra}"),
                        true,
                        cx,
                    );
                }
                Some(Err(err)) => this.db_error(&format!("{head} Failed"), err, cx),
                None => this.db_stopped(head, cx),
            },
            cx,
        );
    }

    fn run_darkbloom_download_model(&mut self, id: String, cx: &mut Cx) {
        self.run_darkbloom_control_action(
            "Download Model",
            json!({ "action": "download", "model": id }),
            true,
            cx,
        );
    }

    fn request_darkbloom_remove_model(&mut self, id: String, name: String, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        if self
            .unlocked_snapshot("Unlock Cloak before removing models.", cx)
            .is_none()
        {
            return;
        }
        self.arm_confirm(DarkbloomConfirm::RemoveModel { id, name }, cx);
    }

    fn run_darkbloom_cancel_op(&mut self, op_id: String, cx: &mut Cx) {
        self.run_darkbloom_control_action(
            "Cancel Operation",
            json!({ "action": "cancel", "operation": op_id }),
            false,
            cx,
        );
    }

    fn run_darkbloom_link_account(&mut self, sign_in_only: bool, cx: &mut Cx) {
        let (head, action) = pick(
            sign_in_only,
            ("Dashboard Sign-In", "account-signin"),
            ("Link Account", "link"),
        );
        self.run_darkbloom_control_action(head, json!({ "action": action }), true, cx);
    }

    fn run_darkbloom_enable_autopilot(&mut self, cx: &mut Cx) {
        let eligible: Vec<String> = self
            .darkbloom
            .telemetry
            .models
            .iter()
            .filter(|m| m.eligible && m.network)
            .map(|m| m.id.clone())
            .collect();
        if eligible.is_empty() {
            return self.fail(
                "No eligible network models fit Darkbloom's memory budget yet.",
                cx,
            );
        }
        let downloaded: Vec<String> = self
            .darkbloom
            .telemetry
            .models
            .iter()
            .filter(|m| m.downloaded && m.eligible && m.network)
            .map(|m| m.id.clone())
            .collect();
        let downloads: Vec<String> = if downloaded.is_empty() {
            eligible.iter().take(1).cloned().collect()
        } else {
            Vec::new()
        };
        let payload = json!({
            "action": "autopilot",
            "models": eligible,
            "pinned": downloaded,
            "downloads": downloads,
            "endpoint": true,
        });
        self.run_darkbloom_control_action("Enable Autopilot", payload, true, cx);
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
        let cancel = Arc::new(AtomicBool::new(false));
        let can_send = self.db_can_send(&snap, &cancel);
        let cw = Arc::clone(&cancel);
        let rt = self.service.runtime_bridge().handle();
        let work = move || {
            let version = rt.block_on(install_verified_darkbloom(&home, &cw, can_send.as_ref()))?;
            let ensure_note = ensure_darkbloom_daemon_blocking(&home).ok();
            Ok::<_, String>((version, ensure_note))
        };
        self.spawn_db_slot(
            true,
            &snap,
            cancel,
            work,
            |this, res, cx| match res {
                Some(Ok((version, ensure_note))) => {
                    let tail = ensure_note.map(|n| format!(" {n}")).unwrap_or_default();
                    this.db_success(
                        "Installed Verified Darkbloom",
                        format!("Verified Team SLDQ2GJ6TL release v{version} installed.{tail}"),
                        true,
                        cx,
                    );
                }
                Some(Err(err)) => this.db_error("Verified Install Failed", err, cx),
                None => this.db_stopped("Verified Install", cx),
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
        let cancel = Arc::new(AtomicBool::new(false));
        let work = move || ensure_darkbloom_daemon_blocking(&home);
        self.spawn_db_slot(
            true,
            &snap,
            cancel,
            work,
            |this, res, cx| match res {
                Some(Ok(msg)) => this.db_success("Darkbloom Connected", msg, true, cx),
                Some(Err(err)) => this.db_error("Start Darkbloom Failed", err, cx),
                None => this.db_stopped("Start Darkbloom", cx),
            },
            cx,
        );
    }

    fn request_darkbloom_dynamic_url(&mut self, url: String, cx: &mut Cx) {
        if !url.starts_with("https://") {
            return self.fail("Blocked non-HTTPS verification URL.", cx);
        }
        let s = self.session.read(cx).clone();
        self.darkbloom.pending_confirm = None;
        if s.locked {
            return self.fail("Unlock Cloak before opening external links.", cx);
        }
        if !session_links_allowed(&s) {
            let why = pick(s.offline_session_enforced, "Offline Session", "Local only");
            return self.fail(
                format!("External links blocked under {why}. Copy {url}."),
                cx,
            );
        }
        self.arm_confirm(DarkbloomConfirm::DynamicExternalUrl(url), cx);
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

    fn request_darkbloom_external_url(&mut self, url: &'static str, cx: &mut Cx) {
        let s = self.session.read(cx).clone();
        self.darkbloom.pending_confirm = None;
        if s.locked {
            return self.fail("Unlock Cloak before opening external links.", cx);
        }
        if !session_links_allowed(&s) {
            let why = pick(s.offline_session_enforced, "Offline Session", "Local only");
            return self.fail(
                format!("External links blocked under {why}. Copy {url}."),
                cx,
            );
        }
        self.arm_confirm(DarkbloomConfirm::ExternalUrl(url), cx);
    }

    fn confirm_darkbloom_action(&mut self, cx: &mut Cx) {
        let Some(pending) = self.darkbloom.pending_confirm.take() else {
            return;
        };
        let Some(snap) = self.snapshot_or_fail(cx) else {
            return;
        };
        match pending {
            DarkbloomConfirm::EarnMode => {
                if snap.locked || !cloud_on(&snap) {
                    return self.fail("Blocked: privacy posture or lock state changed.", cx);
                }
                self.apply_darkbloom_serving_mode_live(DarkbloomServingMode::Earn, cx);
            }
            DarkbloomConfirm::SwitchModel { id, .. } => {
                if snap.locked {
                    return self.fail(SWITCH_LOCKED, cx);
                }
                if self.break_ui_mode(cx) != BreakUiMode::Normal {
                    let m = format!("BreakUI preview: Switch Model confirmed for {id}.");
                    return self.succeed(m, cx);
                }
                self.run_darkbloom_switch_model(id, false, cx);
            }
            DarkbloomConfirm::RemoveModel { id, .. } => {
                if snap.locked {
                    return self.fail("Unlock Cloak before removing models.", cx);
                }
                self.run_darkbloom_control_action(
                    "Remove Model",
                    json!({ "action": "remove", "model": id }),
                    false,
                    cx,
                );
            }
            DarkbloomConfirm::InstallVerified => {
                if snap.locked || !cloud_on(&snap) {
                    return self.fail("Blocked: privacy posture or lock state changed.", cx);
                }
                self.run_darkbloom_install_verified(cx);
            }
            DarkbloomConfirm::ExternalUrl(url) => {
                if !session_links_allowed(&AppSession::from_snapshot(&snap)) {
                    return self.fail("Blocked: privacy posture changed before opening link.", cx);
                }
                if !cfg!(test) && !self.service.is_fixture_mode() {
                    cx.open_url(url);
                }
                self.succeed(format!("Opened external link: {url}"), cx);
            }
            DarkbloomConfirm::DynamicExternalUrl(url) => {
                if !url.starts_with("https://")
                    || !session_links_allowed(&AppSession::from_snapshot(&snap))
                {
                    return self.fail("Blocked: privacy posture changed before opening link.", cx);
                }
                if !cfg!(test) && !self.service.is_fixture_mode() {
                    cx.open_url(&url);
                }
                self.succeed(format!("Opened verification link: {url}"), cx);
            }
        }
    }

    fn run_darkbloom_switch_model(&mut self, id: String, dry: bool, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        let lk = "Unlock Cloak before switching or validating models.";
        let Some((snap, _, home, ctx)) = self.db_ready(lk, cx) else {
            return;
        };
        if self.break_ui_mode(cx) != BreakUiMode::Normal {
            let kind = pick(dry, "dry-run", "live switch");
            return self.succeed(format!("BreakUI preview: {kind} simulated for {id}."), cx);
        }
        if !dry && let Err(e) = self.can_switch(&id) {
            return self.fail(e, cx);
        }
        let h = pick(dry, "Validate (Dry-Run)", "Live Model Switch");
        let meta = (h, "cloak_darkbloom_switch_model", !dry);
        let args = json!({ "model": id, "dryRun": dry });
        let val_id = dry.then(|| id.clone());
        let fmt = move |v: Value, aid: &str| {
            if dry {
                let s = pick(jb(&v, "downloaded"), "downloaded & ready", "not downloaded");
                format!("Dry-run validated for {id}: {s} (zero daemon mutation).")
            } else {
                format!("Model switch submitted for {id} (action {aid}). Refresh to confirm.")
            }
        };
        self.dispatch_db_mcp(&snap, meta, (home, ctx, args), fmt, cx);
        self.darkbloom.active_validate_id = val_id;
    }

    fn run_darkbloom_autopilot(&mut self, op: ApOp, cx: &mut Cx) {
        self.darkbloom.pending_confirm = None;
        let lk = "Unlock Cloak before controlling Model Autopilot.";
        let Some((snap, _, home, ctx)) = self.db_ready(lk, cx) else {
            return;
        };
        let (wire, lbl, _) = op.wire();
        let break_mode = self.break_ui_mode(cx);
        let telemetry = &self.darkbloom.telemetry;
        let dl = match &op {
            ApOp::Pin(id) | ApOp::Unpin(id) => {
                let preview = (break_mode != BreakUiMode::Normal).then(|| {
                    build_break_ui_preview(break_mode, cloud_on(&snap), self.darkbloom.insights_30d)
                });
                let models = &preview.as_ref().unwrap_or(telemetry).models;
                models
                    .iter()
                    .any(|model| model.id == *id && model.downloaded)
            }
            _ => true,
        };
        if op.needs_net(dl) && !cloud_on(&snap) {
            let e = format!("Autopilot '{lbl}' requires Cloud allowed with Offline Session off.");
            return self.fail(e, cx);
        }
        if break_mode != BreakUiMode::Normal {
            return self.succeed(format!("BreakUI preview: Autopilot '{lbl}' gated."), cx);
        }
        let status = telemetry.status.as_ref();
        if status.and_then(st_pair).is_some() {
            return self.fail("Autopilot paused while two-Mac cluster mode is active.", cx);
        }
        let args = match &op {
            ApOp::Pin(id) | ApOp::Unpin(id) => json!({ "action": wire, "models": [id] }),
            _ => json!({ "action": wire }),
        };
        let fmt = move |_: Value, aid: &str| {
            format!("Autopilot '{lbl}' submitted (action {aid}). Refresh to confirm.")
        };
        let meta = ("Model Autopilot", "cloak_darkbloom_autopilot", true);
        self.dispatch_db_mcp(&snap, meta, (home, ctx, args), fmt, cx);
    }

    // ── Renderer: Live Monitor (Read-Only) vs Controls & Local Settings ───────────

    pub(crate) fn render_darkbloom_panel(&self, s: &AppSession, cx: &mut Cx) -> AnyElement {
        let caps = self.service.platform_capabilities();
        if !is_apple_silicon_host(&caps) {
            return self.render_non_host(s, &caps, cx);
        }
        self.render_macos(s, cx)
    }

    fn db_bool(&self, switch: DbSwitch, locked: bool, cx: &mut Cx) -> AnyElement {
        let (id, title, description) = split3(switch.copy);
        let settings = &self.darkbloom.settings;
        let on = (switch.get)(settings);
        let detail = (switch.detail)(settings, description);
        let cb = cx.listener(move |this, enabled: &bool, _, cx| {
            let message = format!(
                "{title} turned {} in the draft.",
                pick(*enabled, "on", "off")
            );
            this.mutate_db(message, |draft| (switch.set)(draft, *enabled), cx);
        });
        switch_row(title, detail, (id, on, locked), cb, cx)
    }
    fn db_strip<V: Copy + PartialEq + 'static>(
        &self,
        id: &'static str,
        items: &[(V, &'static str)],
        cur: V,
        field: fn(&mut DarkbloomState) -> &mut V,
        refresh: bool,
        cx: &mut Cx,
    ) -> Div {
        let weak = cx.weak_entity();
        choice_strip(id, items, cur, move |value, _, cx| {
            let _ = weak.update(cx, |view, cx| {
                let selected = field(&mut view.darkbloom);
                if refresh && *selected == value {
                    return;
                }
                *selected = value;
                if refresh && view.break_ui_mode(cx) == BreakUiMode::Normal {
                    view.refresh_darkbloom_state(cx);
                } else {
                    cx.notify();
                }
            });
        })
    }
    fn db_choice<V: Copy + PartialEq + 'static>(
        &self,
        copy: &'static str,
        items: &[(V, &'static str)],
        (cur, lk): (V, bool),
        f: fn(&mut DarkbloomUiSettings, V),
        cx: &mut Cx,
    ) -> AnyElement {
        let (prefix, title, detail) = split3(copy);
        let buttons = items.iter().enumerate().map(|(index, &(value, label))| {
            let style = pick(cur == value, B::Primary, B::Ghost);
            let cb = cx.listener(move |this, _, _, cx| {
                let message = format!("{title} set to {label}.");
                this.mutate_db(message, move |draft| f(draft, value), cx);
            });
            btn(format!("{prefix}-{index}"), label, style, lk, cb)
        });
        let controls = row_wrap().children(buttons);
        row_sub(title, detail, controls, cx)
    }
    fn db_hours(
        &self,
        q: bool,
        t: &'static str,
        sub: String,
        (st, en): (u8, u8),
        lk: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let c = row_wrap()
            .child(db_b(C::Hour(q, true, 23), lk, cx))
            .child(quiet_value(fmt_h(st), cx))
            .child(db_b(C::Hour(q, true, 1), lk, cx))
            .child(quiet_value("to", cx))
            .child(db_b(C::Hour(q, false, 23), lk, cx))
            .child(quiet_value(fmt_h(en), cx))
            .child(db_b(C::Hour(q, false, 1), lk, cx));
        row_sub(t, sub, c, cx)
    }
    fn db_ram(
        &self,
        iu: bool,
        step: i16,
        (cur, cap, lk): (u16, u16, bool),
        lbl: String,
        cx: &mut Cx,
    ) -> Div {
        let manual = iu || cur > 0;
        let dec = lk || (manual && cur <= 4);
        let inc = lk || (manual && cur >= cap);
        let mut r = row_wrap()
            .child(db_b(C::Ram(iu, Some(-step)), dec, cx))
            .child(quiet_value(lbl, cx))
            .child(db_b(C::Ram(iu, Some(step)), inc, cx));
        if !iu {
            r = r.child(db_s(C::Ram(false, None), cur == 0, lk, cx));
        }
        r
    }
    fn refresh_blocked(&self, session: &AppSession, cx: &App) -> bool {
        session.locked || self.darkbloom.probe.busy || self.break_ui_mode(cx) != BreakUiMode::Normal
    }

    fn render_pause(&self, s: &AppSession, cx: &mut Cx) -> Stateful<Div> {
        let (t, b) = pause_copy(s);
        let cta = (!s.locked).then(|| db_p(C::Settings(0), false, cx));
        act_banner("darkbloom-privacy-pause", T::SecurityOrange, t, b, cta, cx)
    }
    fn render_confirm(&self, s: &AppSession, net_ok: bool, cx: &mut Cx) -> Option<Stateful<Div>> {
        let mut actions = row_wrap();
        let (id, tone, title, detail, ok) = match self.darkbloom.pending_confirm.as_ref()? {
            DarkbloomConfirm::EarnMode => (
                "darkbloom-serving-confirm",
                T::SecurityOrange,
                "Confirm Earn Mode".into(),
                "Enables/resumes Darkbloom Model Autopilot over 127.0.0.1 and saves Earn mode."
                    .into(),
                db_p(C::Confirm(0), s.locked || !net_ok, cx),
            ),
            DarkbloomConfirm::SwitchModel { id, name } => (
                "darkbloom-switch-confirm",
                T::SecurityOrange,
                format!("Confirm Live Model Switch · {}", end_truncate(name, 48)),
                format!("Hot-swaps Darkbloom over 127.0.0.1 to {id} (dryRun: false)."),
                db_p(C::Confirm(1), s.locked || self.darkbloom.control.busy, cx),
            ),
            DarkbloomConfirm::RemoveModel { id, name } => (
                "darkbloom-remove-confirm",
                T::SecurityOrange,
                format!("Confirm Model Removal · {}", end_truncate(name, 48)),
                format!("Deletes local Darkbloom model weights for {id} from disk."),
                db_btn(
                    C::Confirm(3),
                    B::Danger,
                    s.locked || self.darkbloom.control.busy,
                    cx,
                ),
            ),
            DarkbloomConfirm::InstallVerified => (
                "darkbloom-install-confirm",
                T::InfoBlue,
                "Confirm Verified Darkbloom Install".into(),
                "Downloads latest Apple Silicon release from api.darkbloom.dev, verifies SHA-256 \
                 and Apple Developer ID Team SLDQ2GJ6TL, and stages into ~/.darkbloom."
                    .into(),
                db_p(
                    C::Confirm(4),
                    s.locked || !net_ok || self.darkbloom.control.busy,
                    cx,
                ),
            ),
            DarkbloomConfirm::ExternalUrl(u) => {
                actions = actions.child(db_g(C::Copy(0, (*u).into()), cx));
                (
                    "darkbloom-external-confirm",
                    T::InfoBlue,
                    "Confirm External Link".into(),
                    end_truncate(u, 80),
                    db_p(C::Confirm(2), !session_links_allowed(s), cx),
                )
            }
            DarkbloomConfirm::DynamicExternalUrl(u) => {
                actions = actions.child(db_g(C::Copy(0, u.clone()), cx));
                (
                    "darkbloom-dyn-external-confirm",
                    T::InfoBlue,
                    "Confirm Verification Link".into(),
                    end_truncate(u, 80),
                    db_p(C::Confirm(5), !session_links_allowed(s), cx),
                )
            }
        };
        let actions = actions
            .child(ok)
            .child(db_g(C::Cancel, cx))
            .into_any_element();
        Some(act_banner(id, tone, title, detail, Some(actions), cx))
    }

    fn render_non_host(
        &self,
        s: &AppSession,
        caps: &PlatformCapabilities,
        cx: &mut Cx,
    ) -> AnyElement {
        let ok = session_links_allowed(s);
        let note = if s.locked {
            "Unlock Cloak to open or copy links."
        } else {
            let a = "Opens https://darkbloom.dev in your browser after confirmation.";
            pick(ok, a, "Current privacy mode blocks external links.")
        };
        let plat = match (caps.os, caps.arch) {
            ("windows", _) => "Windows".into(),
            ("linux", _) => "Linux".into(),
            ("macos", "x86_64") => "Intel Mac (macOS x86_64)".into(),
            (o, a) => format!("{o}/{a}"),
        };
        let acts = row_wrap()
            .child(db_p(C::WorkTab(WorkTabId::Taskmarket), false, cx))
            .child(db_g(C::Funds, cx))
            .child(db_b(C::Docs(true), !ok, cx))
            .child(db_b(C::Copy(1, DOCS_URL.into()), s.locked, cx));
        let hd = "Apple Silicon serving unavailable on this OS/arch.";
        let pv = format!("{}/{}", caps.os, caps.arch);
        let rows = [
            row_sub("Available Work & Funds Actions", note, acts, cx),
            kv_sub("Host Platform", hd, pv, cx),
        ];
        let body =
            "Darkbloom host serving requires an Apple Silicon Mac. Use Taskmarket for local tasks.";
        let title = format!("Running on {plat}");
        let nh_hdr = db_heading("Darkbloom Idle Earn", "Apple Silicon Mac only", cx);
        col()
            .child(nh_hdr)
            .child(banner(T::InfoBlue, title, body, cx))
            .when(!ok, |c| c.child(self.render_pause(s, cx)))
            .child(grouped_rows("darkbloom-nonhost-actions", rows, cx))
            .children(self.render_confirm(s, false, cx))
            .child(self.render_networks("macOS Apple Silicon", cx))
            .into_any_element()
    }

    fn render_macos(&self, s: &AppSession, cx: &mut Cx) -> AnyElement {
        let net_ok = self.is_network_allowed(s);
        let break_mode = self.break_ui_mode(cx);
        let norm = break_mode == BreakUiMode::Normal;
        let prev = (!norm)
            .then(|| build_break_ui_preview(break_mode, net_ok, self.darkbloom.insights_30d));
        let empty = DarkbloomTelemetry::default();
        let live_ok = !norm
            || (self.darkbloom.stale_reason.is_none() && self.darkbloom.connection_error.is_none());
        let tel = prev
            .as_ref()
            .unwrap_or(pick(live_ok, &self.darkbloom.telemetry, &empty));
        let lease = if !norm {
            let fg = self.detect_fg_preemption();
            evaluate_darkbloom_lease(tel.status.as_ref(), None, None, false, fg.as_ref())
        } else {
            self.live_darkbloom_lease_state()
        };
        let busy = self.darkbloom.probe.busy;
        let chk = norm && busy && lease.kind == LeaseKind::Unavailable(0);
        let (lbl, tone) = pick(
            chk,
            ("Checking local service…", T::InfoBlue),
            (lease.badge, lease.tone),
        );
        let sub = match (busy, &self.darkbloom.last_updated_label) {
            (true, _) => "Checking local Darkbloom loopback control service…".into(),
            (false, Some(ts)) => format!("Loopback 127.0.0.1 · Checked {ts} · Monitor + Controls"),
            (false, None) => "Loopback 127.0.0.1 control API via 0600 connection.json".into(),
        };
        let body = match self.darkbloom.sub_tab {
            1 => self.render_models_tab(s, tel, net_ok, cx),
            2 => self.render_activity_tab(s, tel, net_ok, cx),
            3 => self.render_hardware_tab(s, tel, &lease, cx),
            _ => self.render_serve_tab(s, tel, &lease, net_ok, cx),
        };
        let rb = db_b(C::Refresh(0, busy), self.refresh_blocked(s, cx), cx);
        let hdr_r = btn_pair(status_pill(lbl, tone, cx), rb);
        let stabs = &[
            (0, "Serve"),
            (1, "Models"),
            (2, "Activity"),
            (3, "Hardware"),
        ];
        let tabs = self.db_strip(
            "darkbloom-subtab",
            stabs,
            self.darkbloom.sub_tab,
            |state| &mut state.sub_tab,
            false,
            cx,
        );
        let dev = is_dev_channel(self.service.is_fixture_mode());
        let dev_t = "Cloak Dev shares your Mac's live Darkbloom service";
        let dev_n = "Supported controls affect your Mac's shared Darkbloom daemon.";
        let hdr_left = db_heading("Apple Silicon Host", sub, cx).min_w_0();
        let hdr_row = wrap_bar().justify_between().child(hdr_left).child(hdr_r);
        let dirty_bar = self.render_draft_banner(s, norm, cx);
        col()
            .when(dev, |c| c.child(db_warning(dev_t, dev_n, cx)))
            .when(s.locked || !net_ok, |c| c.child(self.render_pause(s, cx)))
            .child(hdr_row)
            .child(tabs)
            .children(dirty_bar)
            .children(self.render_confirm(s, net_ok, cx))
            .child(body)
            .into_any_element()
    }

    fn render_draft_banner(
        &self,
        s: &AppSession,
        norm: bool,
        cx: &mut Cx,
    ) -> Option<Stateful<Div>> {
        let ctrl_busy = self.darkbloom.control.busy;
        let probe_busy = self.darkbloom.probe.busy;
        if norm && let Some(conflict) = &self.darkbloom.settings_apply_conflict {
            let acts = row_wrap()
                .child(db_b(C::Refresh(5, false), s.locked || probe_busy, cx))
                .child(db_p(C::DiscardDraft(2), s.locked || ctrl_busy, cx))
                .into_any_element();
            return Some(act_banner(
                "darkbloom-settings-conflict",
                T::SecurityOrange,
                "Settings Revision Conflict",
                conflict.clone(),
                Some(acts),
                cx,
            ));
        }
        if !self.darkbloom.has_unsaved_changes() {
            return None;
        }
        let fields = self.darkbloom.dirty_field_labels().join(", ");
        let connected = norm && self.darkbloom.is_live_connected();
        let can_save_daemon = norm && !s.locked && !ctrl_busy && !probe_busy && connected;
        let detail = if !norm {
            format!("Pending preview edits ({fields}) — saving disabled in BreakUI preview.")
        } else if s.locked {
            format!("Pending edits ({fields}) — unlock Cloak to save or discard.")
        } else if connected {
            match &self.darkbloom.synced_settings_revision {
                Some(rev) => format!(
                    "Pending edits: {fields} · Synced daemon rev {}.",
                    end_truncate(rev, 20)
                ),
                None => format!(
                    "Pending edits: {fields} · Loopback connected (daemon reports no settings revision)."
                ),
            }
        } else {
            format!(
                "Pending edits: {fields} · Connect Darkbloom to apply to daemon, or save locally."
            )
        };
        let mut acts = row_wrap().child(db_b(C::DiscardDraft(0), s.locked || ctrl_busy, cx));
        if norm && !connected {
            acts = acts.child(db_b(C::SaveLocalOnly, s.locked || ctrl_busy, cx));
        }
        acts = acts.child(db_p(C::SaveToDaemon(0, ctrl_busy), !can_save_daemon, cx));
        Some(act_banner(
            "darkbloom-unsaved-changes",
            T::InfoBlue,
            "Unsaved changes",
            detail,
            Some(acts.into_any_element()),
            cx,
        ))
    }

    fn render_serve_tab(
        &self,
        s: &AppSession,
        tel: &DarkbloomTelemetry,
        lease: &DarkbloomLease,
        net_ok: bool,
        cx: &mut Cx,
    ) -> Div {
        let (st, cfg) = (tel.status.as_ref(), &self.darkbloom.settings);
        let dis = s.locked || self.darkbloom.control.busy;
        let m_btns = row_wrap().children(DarkbloomServingMode::ALL.iter().map(|&m| {
            let blk = m == DarkbloomServingMode::Earn && !net_ok;
            db_s(C::Mode(m), cfg.serving_mode == m, dis || blk, cx)
        }));
        let m_sub =
            "Off stops serving, Local pauses network earning, Earn enables/resumes Autopilot.";
        let mut ctrl = vec![
            row_sub("Serving Mode", m_sub, m_btns, cx),
            self.db_bool(HANDOFF, s.locked, cx),
        ];
        if self.break_ui_mode(cx) == BreakUiMode::Normal
            && let Some((ok, h, d)) = &self.darkbloom.last_control_note
        {
            let label = pick(*ok, "Last action", "Error");
            ctrl.push(kv_sub(h.clone(), d.clone(), label, cx));
        }
        let running = st.filter(|status| st_run(status));
        let (d_sum, ap_sub, ap_val) = if let Some(status) = running {
            let daemon = obj(status, "daemon");
            let state = text_or(daemon, "state", "stopped");
            let version = text_or(daemon, "version", "unknown");
            let pid = ju(daemon, "pid").map_or("PID ?".into(), |pid| format!("PID {pid}"));
            let account = if jb(daemon, "linked") {
                js(daemon, "providerName")
                    .or_else(|| js(obj(daemon, "machine"), "name"))
                    .map_or("Linked".into(), |name| {
                        format!("Linked ({})", end_truncate(&name, 28))
                    })
            } else {
                "Not linked".into()
            };
            let service = format!("{state} · v{version} · {pid} · {account}");
            let models = active_model_names(arr(daemon, "activeModels"), "No active model");
            let autopilot = obj(daemon, "autopilot");
            let (pool, mode) = if let Some(pair) = st_pair(status) {
                (format!("Cluster ({pair})"), "Cluster")
            } else if jb(autopilot, "enabled") {
                let (selected, pinned) = pool_counts(autopilot);
                let mode = pick(jb(autopilot, "paused"), "Paused", "Autopilot");
                (format!("{selected} in pool · {pinned} pinned"), mode)
            } else {
                ("Manual selection".into(), "Off")
            };
            let summary = format!("{} · {pool}", end_truncate(&models, 44));
            (service, summary, mode)
        } else {
            let installed = st.is_some_and(|status| jb(status, "installed"));
            let service = pick(
                installed,
                "Installed locally, control daemon stopped",
                "Not connected to local Darkbloom service",
            );
            (
                service.into(),
                "Unavailable while daemon is offline.".into(),
                "Offline",
            )
        };
        let mv = match lease.kind {
            LeaseKind::Running(e) => pick(e, "Earning", "Running"),
            LeaseKind::Starting | LeaseKind::Paused => lease.badge,
            LeaseKind::Idle => "Idle",
            LeaseKind::Unavailable(_) => "Offline",
            LeaseKind::Stale => "Stale",
        };
        let sc = pick(cfg.schedule_enabled, "on", "off");
        let hw_s = format!("Idle unload {} · Schedule {sc}", cfg.unload_label());
        let cmds = [
            C::Tab(0, 1),
            C::Tab(0, 3),
            C::LocalModels(0),
            C::Settings(1),
        ];
        let nav = row_wrap().children(cmds.map(|c| db_g(c, cx)));
        let nav_d = "Jump to Models, Hardware, Local → Models, or Settings.";
        let mon = [
            kv_sub(
                "MemoryGovernor Lease",
                lease.detail.clone(),
                lease.badge,
                cx,
            ),
            kv_sub("Darkbloom Service", d_sum, mv, cx),
            kv_sub("Active Model & Autopilot", ap_sub, ap_val, cx),
            row_sub(
                "Schedule and unload preferences",
                hw_s,
                db_g(C::Tab(1, 3), cx),
                cx,
            ),
            row_sub("Quick Navigation", nav_d, nav, cx),
        ];
        let graph = obj(st.unwrap_or(&Value::Null), "actionGraph");
        let mut detail = lease.detail.clone();
        let refresh =
            |tone, title: &str, initial| (tone, title.to_owned(), Some(C::Refresh(4, initial)));
        let (tone, title, command) = match lease.kind {
            _ if s.locked => {
                detail = "Telemetry cleared while locked.".into();
                let title = "Unlock Cloak to inspect Darkbloom";
                (T::SecurityOrange, title.into(), None)
            }
            LeaseKind::Stale => {
                let title = "Action guide · Re-check local Darkbloom service";
                refresh(T::ErrorRed, title, true)
            }
            LeaseKind::Paused => (
                lease.tone,
                "Darkbloom is paused".into(),
                Some(C::Refresh(9, false)),
            ),
            LeaseKind::Starting => refresh(lease.tone, "Darkbloom is starting", false),
            LeaseKind::Running(earning) => {
                if earning {
                    detail = text_or(graph, "fundingNote", "No deposit required.");
                }
                let title = pick(
                    earning,
                    "Darkbloom is earning on this Mac",
                    "Darkbloom is running",
                );
                (lease.tone, title.into(), Some(C::Tab(4, 2)))
            }
            LeaseKind::Idle => {
                if let Some(blocker) = arr(graph, "blockers").first() {
                    let title = text_or(blocker, "title", "Next step");
                    detail = js(blocker, "detail").unwrap_or(detail);
                    let verify_url = self
                        .darkbloom
                        .active_operations
                        .iter()
                        .find_map(|op| op.verification_url.clone());
                    let action = match js(blocker, "code").as_deref() {
                        Some("policy_blocked") => C::Settings(4),
                        Some("no_fitting_model" | "needs_model") => C::Tab(4, 1),
                        Some("account_not_linked") => C::LinkAccount(0),
                        Some("dashboard_sign_in_needed") => C::AccountSignIn(0),
                        Some("linking_in_progress") if verify_url.is_some() => {
                            C::OpenDynamicUrl(0, verify_url.unwrap())
                        }
                        _ => C::Refresh(4, true),
                    };
                    let title = format!("Next step · {}", end_truncate(&title, 48));
                    (T::InfoBlue, title, Some(action))
                } else {
                    (
                        T::InfoBlue,
                        "Darkbloom connected and ready".into(),
                        Some(C::Tab(4, 1)),
                    )
                }
            }
            LeaseKind::Unavailable(0) => {
                let checking = "Checking local Darkbloom control service…";
                let check = "Next step · Check local Darkbloom service";
                refresh(
                    T::InfoBlue,
                    pick(self.darkbloom.probe.busy, checking, check),
                    true,
                )
            }
            LeaseKind::Unavailable(1) => {
                let title = "Next step · Repair ~/.darkbloom/desktop/connection.json";
                refresh(T::SecurityOrange, title, false)
            }
            LeaseKind::Unavailable(2) => (
                T::Neutral,
                "Next step · Start local Darkbloom control service".into(),
                Some(C::EnsureDaemon(0)),
            ),
            LeaseKind::Unavailable(_) => (
                T::Neutral,
                "Next step · Install verified Darkbloom runtime".into(),
                Some(C::InstallVerified(0)),
            ),
        };
        let cta = command.map(|cmd| {
            let disabled = match &cmd {
                C::Refresh(..) => self.refresh_blocked(s, cx),
                C::InstallVerified(_) | C::LinkAccount(_) | C::AccountSignIn(_) => {
                    s.locked || !net_ok || self.darkbloom.control.busy
                }
                C::EnsureDaemon(_) => s.locked || self.darkbloom.control.busy,
                C::OpenDynamicUrl(_, _) => !session_links_allowed(s),
                _ => false,
            };
            db_p(cmd, disabled, cx)
        });
        let guide = act_banner("darkbloom-action-guide", tone, title, detail, cta, cx);
        let ops_card = self.render_active_operations_card(s, cx);
        col()
            .child(guide)
            .when_some(self.darkbloom.active_qos_pause.as_ref(), |c, reason| {
                c.child(banner(
                    T::SecurityOrange,
                    "QoS Auto-Pause Active",
                    reason.clone(),
                    cx,
                ))
            })
            .children(ops_card)
            .child(sec(0, ctrl, cx))
            .when_some(tel.hardware.as_ref(), |c, hw| {
                c.child(self.render_hw_strip(hw, cx))
            })
            .child(sec(1, mon, cx))
            .when(running.is_none(), |c| {
                c.child(self.render_setup(s, lease, net_ok, cx))
            })
            .child(self.render_networks(pick(running.is_some(), "Connected", "Available"), cx))
    }

    fn render_active_operations_card(&self, s: &AppSession, cx: &mut Cx) -> Option<Stateful<Div>> {
        if self.break_ui_mode(cx) != BreakUiMode::Normal
            || self.darkbloom.active_operations.is_empty()
        {
            return None;
        }
        let dis = s.locked || self.darkbloom.control.busy;
        let rows: Vec<AnyElement> = self
            .darkbloom
            .active_operations
            .iter()
            .enumerate()
            .map(|(ix, op)| {
                let mut desc = Vec::new();
                if let Some(ref m) = op.model {
                    desc.push(m.clone());
                }
                if let Some(p) = op.progress {
                    desc.push(format!("{}%", pct(p)));
                }
                if let Some(ref code) = op.user_code {
                    desc.push(format!("Code: {code}"));
                }
                if let Some(ref msg) = op.message {
                    desc.push(msg.clone());
                }
                let mut acts = row_wrap();
                if let Some(ref url) = op.verification_url {
                    acts = acts
                        .child(db_p(
                            C::OpenDynamicUrl(ix as u8 + 1, url.clone()),
                            !session_links_allowed(s),
                            cx,
                        ))
                        .child(db_b(C::Copy(0, url.clone()), s.locked, cx));
                }
                acts = acts.child(db_btn(C::CancelOp(ix, op.id.clone()), B::Danger, dis, cx));
                row_sub(
                    format!("Active {} · {}", op.action, op.state),
                    if desc.is_empty() {
                        format!("Action {}", end_truncate(&op.id, 18))
                    } else {
                        desc.join(" · ")
                    },
                    acts,
                    cx,
                )
            })
            .collect();
        Some(grouped_rows("darkbloom-active-operations", rows, cx))
    }

    fn render_hw_strip(&self, hw: &Value, cx: &App) -> Stateful<Div> {
        let (topo, samp) = (obj(hw, "topology"), obj(hw, "sample"));
        let (sg, sm, sc, sa) = (
            obj(samp, "gpu"),
            obj(samp, "memory"),
            obj(samp, "cpu"),
            obj(samp, "ane"),
        );
        let loads: Vec<f64> = arr(sc, "load")
            .iter()
            .filter_map(Value::as_f64)
            .filter(|f| f.is_finite())
            .map(|f| f.clamp(0.0, 1.0))
            .collect();
        let cpu = (!loads.is_empty()).then(|| loads.iter().sum::<f64>() / loads.len() as f64);
        let gs = match (jf(sg, "providerShare"), jf(sg, "memoryInUseGb")) {
            (Some(s), Some(g)) => format!("Darkbloom {}% · {g:.1} GB", pct(s)),
            (Some(s), None) => format!("Darkbloom {}%", pct(s)),
            (None, Some(g)) => format!("{g:.1} GB GPU"),
            (None, None) => pick(jb(obj(samp, "provider"), "running"), "Active", "Idle").into(),
        };
        let cs = match (jf(sg, "frequencyMhz"), ju(obj(topo, "gpu"), "maxMhz")) {
            (Some(c), Some(m)) => format!("{c:.0} / {m} MHz"),
            (Some(c), None) => format!("{c:.0} MHz"),
            _ => "Clock pending".into(),
        };
        let ms = match (jf(sm, "usedGb"), jf(sm, "wiredGb")) {
            (Some(u), Some(w)) => format!("{u:.1} GB used · {w:.1} wired"),
            (Some(u), None) => format!("{u:.1} GB used"),
            _ => "Unified memory".into(),
        };
        let ane_fb = || pick(jb(obj(topo, "ane"), "present"), "ANE idle", "No ANE").into();
        let ane = jf(sa, "powerW")
            .map(|w| format!("ANE {w:.1} W"))
            .or_else(|| jf(sa, "active").map(|a| format!("ANE {}%", pct(a))))
            .unwrap_or_else(ane_fb);
        let raw_c = text_or(topo, "chip", "Apple Silicon");
        let chip = end_truncate(&raw_c, 56);
        let th = text_or(obj(samp, "thermal"), "state", "unknown");
        let pr = text_or(sm, "pressure", "unknown");
        let gv = jf(sg, "utilization").map_or("—".into(), |u| format!("{}%", pct(u)));
        let pv = jf(sg, "powerW").map_or("—".into(), |w| format!("{w:.1} W"));
        let bv = jf(sm, "bandwidthGbps").map_or("—".into(), |x| format!("{x:.1} GB/s"));
        let cv = cpu.map_or("—".into(), |c| format!("{}%", pct(c)));
        let m = [
            ("GPU", gv, gs),
            ("Power & Clock", pv, cs),
            ("DRAM Bandwidth", bv, ms),
            ("CPU & ANE", cv, format!("{} cores · {ane}", loads.len())),
        ];
        let memory = obj(topo, "memory");
        let positive = |key| jf(memory, key).filter(|value| *value > 0.0);
        let cores = ju(obj(topo, "gpu"), "cores").filter(|count| *count > 0);
        let mut specs = Vec::new();
        specs.extend(js(topo, "model").map(|model| end_truncate(&model, 24)));
        specs.extend(cores.map(|count| format!("{count}-core GPU")));
        specs.extend(positive("totalGb").map(|size| format!("{size:.0} GB unified")));
        specs.extend(positive("peakBandwidthGbps").map(|rate| format!("{rate:.0} GB/s peak")));
        specs.push(format!(
            "Thermal: {th} · RAM: {pr} · Read-only Apple Silicon counters"
        ));
        let sub = specs.join(" · ");
        col()
            .id("darkbloom-hw-strip")
            .child(section_sub(chip, sub, cx))
            .child(metrics_rows(m, cx))
    }

    fn render_setup(
        &self,
        s: &AppSession,
        lease: &DarkbloomLease,
        net_ok: bool,
        cx: &mut Cx,
    ) -> Div {
        let chk = db_b(C::Refresh(1, false), self.refresh_blocked(s, cx), cx);
        let docs = db_b(C::Docs(false), !session_links_allowed(s), cx);
        let ctrl_dis = s.locked || self.darkbloom.control.busy;
        let primary = match lease.kind {
            LeaseKind::Unavailable(2) => db_p(C::EnsureDaemon(1), ctrl_dis, cx),
            LeaseKind::Unavailable(3) | LeaseKind::Unavailable(0) => {
                db_p(C::InstallVerified(1), ctrl_dis || !net_ok, cx)
            }
            _ => db_p(C::EnsureDaemon(1), ctrl_dis, cx),
        };
        let cli = "Cloak verifies Apple Developer ID Team SLDQ2GJ6TL and SHA-256 digests before staging into ~/.darkbloom.";
        let sb = match lease.kind {
            LeaseKind::Stale => "Stale / Disconnected",
            LeaseKind::Unavailable(0) if self.darkbloom.probe.busy => "Checking…",
            LeaseKind::Unavailable(0) => "Not checked yet",
            LeaseKind::Unavailable(1) => "Connection rejected",
            LeaseKind::Unavailable(2) => "Not connected",
            _ => "Not installed",
        };
        let r0 = kv_sub("Local Runtime Status", lease.detail.clone(), sb, cx);
        let r1 = row_sub(
            "Signed Runtime & Connect",
            cli,
            row_wrap().child(primary).child(chk).child(docs),
            cx,
        );
        sec(2, [r0, r1], cx)
    }

    fn render_networks(&self, dk: &'static str, cx: &mut Cx) -> Div {
        let ant = db_g(C::WorkTab(WorkTabId::Antseed), cx);
        let r0 = kv_sub(
            "Darkbloom · console.darkbloom.dev",
            "Apple Silicon idle serving.",
            dk,
            cx,
        );
        let r1 = row_sub(
            "Antseed · USDC on Base · ANTS",
            "Serve local inference with Colony across macOS, Windows, Linux.",
            ant,
            cx,
        );
        let gonka =
            "Gonka · Network rewards (DePIN)|Shared AI compute network (early).|Researching";
        let r2 = info_row(gonka, cx);
        sec(3, [r0, r1, r2], cx)
    }

    fn render_autopilot_row(
        &self,
        s: &AppSession,
        st: Option<&Value>,
        net_ok: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let dis = s.locked || self.darkbloom.control.busy;
        let title = "Model Autopilot Controls";
        let Some(st) = st.filter(|v| st_run(v)) else {
            return kv_sub(
                title,
                "Connect Darkbloom to manage Autopilot.",
                "Offline",
                cx,
            );
        };
        if let Some(pair) = st_pair(st) {
            let detail = format!("Paused in cluster mode ({pair}).");
            return kv_sub(title, detail, "Cluster active", cx);
        }
        let daemon = obj(st, "daemon");
        let ap = obj(daemon, "autopilot");
        if jb(ap, "enabled") {
            let paused = jb(ap, "paused");
            let phase = if paused {
                "Paused".into()
            } else {
                text_or(ap, "phase", "Active")
            };
            let (selected, pinned) = pool_counts(ap);
            let count = human_plural(selected, "model", "models");
            let blocked = pick(net_ok, "", " · Resume/Sync blocked");
            let sub = format!("{count} in pool · {pinned} pinned · {phase}{blocked}");
            let op = if paused { ApOp::Resume } else { ApOp::Pause };
            let toggle = db_s(C::Ap(op), paused, dis || (paused && !net_ok), cx);
            let sync = db_b(C::Ap(ApOp::Sync), dis || !net_ok, cx);
            let disable = db_btn(C::Ap(ApOp::Disable), B::Danger, dis, cx);
            return row_sub(title, sub, btn_pair(toggle, sync).child(disable), cx);
        }
        let elig = ju(obj(st, "actionGraph"), "eligibleModelCount").unwrap_or(0);
        if !net_ok {
            let settings = db_b(C::Settings(2), s.locked, cx);
            let detail = "Cloak needs Cloud allowed with Offline Session off to sync Autopilot.";
            return row_sub(title, detail, settings, cx);
        }
        if !jb(daemon, "linked") {
            let link_btn = db_p(C::LinkAccount(1), dis || !net_ok, cx);
            return row_sub(
                title,
                "Link your Darkbloom provider account directly from Cloak before enrolling Autopilot.",
                link_btn,
                cx,
            );
        }
        if elig == 0 {
            let refresh = db_b(C::Refresh(7, false), self.refresh_blocked(s, cx), cx);
            return row_sub(
                title,
                "Darkbloom reports no eligible model within its memory budget.",
                refresh,
                cx,
            );
        }
        let enable = db_p(C::EnableAutopilot, dis || !net_ok, cx);
        row_sub(
            title,
            "Enroll eligible models into Model Autopilot with local endpoint handoff enabled.",
            enable,
            cx,
        )
    }

    fn render_models_tab(
        &self,
        s: &AppSession,
        tel: &DarkbloomTelemetry,
        net_ok: bool,
        cx: &mut Cx,
    ) -> Div {
        let st = tel.status.as_ref();
        let pb = tel.pin_budget_gb.or_else(|| st.and_then(st_pin));
        let cap = pb.map_or("RAM fit reported by Darkbloom".into(), |g| {
            format!("Pin budget: {g:.0} GB")
        });
        let mf = &[(0, "Recommended"), (1, "All Network"), (2, "On This Mac")];
        let strip = self.db_strip(
            "darkbloom-model-filter",
            mf,
            self.darkbloom.model_filter,
            |state| &mut state.model_filter,
            false,
            cx,
        );
        let note = format!(
            "{cap} · {}",
            pick(net_ok, "Per-chip earnings on", "Local fit only")
        );
        let bar = wrap_bar()
            .justify_between()
            .child(strip)
            .child(quiet_value(note, cx));
        let ap_r = self.render_autopilot_row(s, st, net_ok, cx);
        let is_normal = self.break_ui_mode(cx) == BreakUiMode::Normal;
        let mut out = col().child(sec(4, [ap_r], cx));
        if let Some(ops_card) = self.render_active_operations_card(s, cx) {
            out = out.child(ops_card);
        }
        if is_normal && let Some((ok, title, detail)) = &self.darkbloom.last_control_note {
            let tone = pick(*ok, T::InfoBlue, T::ErrorRed);
            out = out.child(banner(tone, title.clone(), detail.clone(), cx));
        }
        out = out.child(bar);
        if !st.is_some_and(st_run) {
            let title = "Model Catalog Unavailable (Offline)";
            let detail = "Start Darkbloom or open Local → Models.";
            let action = db_g(C::LocalModels(1), cx);
            return out.child(card1("darkbloom-models-offline", title, detail, action, cx));
        }
        if is_normal && let Some(err) = &tel.models_error {
            return out.child(db_warning("Model catalog error", err.clone(), cx));
        }
        let mut flt: Vec<&DarkbloomModelEntry> = tel
            .models
            .iter()
            .filter(|m| match self.darkbloom.model_filter {
                1 => m.network,
                2 => m.downloaded,
                _ => m.eligible && m.network,
            })
            .collect();
        flt.sort_by_cached_key(|model| {
            let earnings = model.chip_median_micro_usd_day.unwrap_or(0);
            let rank = std::cmp::Reverse((model.serving, model.eligible, earnings));
            (rank, model.display_name.to_ascii_lowercase())
        });
        if flt.is_empty() {
            let cat_err = st.and_then(|v| {
                arr(obj(v, "actionGraph"), "blockers")
                    .iter()
                    .find(|b| js(b, "code").as_deref() == Some("catalog_unavailable"))
                    .and_then(|b| js(b, "detail"))
                    .map(|d| format!("Model catalog unavailable: {}", redact_diagnostic_text(&d)))
            });
            let msg = cat_err.unwrap_or_else(|| {
                match self.darkbloom.model_filter {
                    2 => "Download a model in Darkbloom, then refresh here.",
                    1 => "No network models reported by daemon.",
                    _ => "Darkbloom reports no eligible model within its memory budget.",
                }
                .into()
            });
            let action = db_b(C::Refresh(8, false), self.refresh_blocked(s, cx), cx);
            return out.child(card1(
                "darkbloom-models-empty",
                "No Models In Filter",
                msg,
                action,
                cx,
            ));
        }
        let ap_on = st.is_some_and(|v| {
            jb(obj(obj(v, "daemon"), "autopilot"), "enabled") && st_pair(v).is_none()
        });
        let dis = s.locked || self.darkbloom.control.busy;
        let val_id = self.darkbloom.active_validate_id.as_deref();
        let mut rows = Vec::new();
        for (ix, model) in flt.iter().enumerate() {
            let mut acts = row_wrap();
            if ap_on && (model.pinned || model.downloaded || (net_ok && model.in_autopilot_pool)) {
                let pd = dis || (!model.pinned && !model.downloaded && !net_ok);
                acts = acts.child(db_b(C::Pin(ix, model.id.clone(), model.pinned), pd, cx));
            }
            if model.serving {
                acts = acts.child(status_pill("Serving", T::LiveGreen, cx));
            } else {
                if model.downloaded {
                    let v_busy = self.darkbloom.control.busy && val_id == Some(model.id.as_str());
                    acts = acts
                        .child(db_b(C::Validate(ix, model.id.clone(), v_busy), dis, cx))
                        .child(db_btn(
                            C::RemoveModel(ix, model.id.clone(), model.display_name.clone()),
                            B::Danger,
                            dis,
                            cx,
                        ));
                    let can = model.eligible;
                    let sw = C::Switch(ix, model.id.clone(), model.display_name.clone());
                    acts = acts.child(db_s(sw, can, dis || !can, cx));
                } else if model.eligible {
                    acts = acts.child(db_p(
                        C::DownloadModel(ix, model.id.clone()),
                        dis || !net_ok,
                        cx,
                    ));
                } else {
                    acts = acts.child(quiet_value("Too large", cx));
                }
            }
            let title = end_truncate(&model.display_name, 52);
            let detail = end_truncate(&model.sub(net_ok, true), 92);
            rows.push(row_sub(title, detail, acts, cx));
        }
        out.child(grouped_rows("darkbloom-models-list", rows, cx))
    }

    fn render_activity_tab(
        &self,
        s: &AppSession,
        tel: &DarkbloomTelemetry,
        net_ok: bool,
        cx: &mut Cx,
    ) -> Div {
        let running = tel.status.as_ref().filter(|status| st_run(status));
        if s.locked || !net_ok {
            let (t, d) = ("Earnings data unavailable in Cloak", pause_copy(s).1);
            let settings = db_p(C::Settings(3), s.locked, cx);
            let card = card1("darkbloom-activity-blocked", t, d, settings, cx);
            return col().child(card).when_some(running, |col, status| {
                col.child(self.render_live_monitor(status, cx))
            });
        }
        let Some(st) = running else {
            let (t, d) = (
                "Activity Unavailable (Offline)",
                "Connect local Darkbloom to inspect earnings.",
            );
            let check = db_b(C::Refresh(2, false), self.refresh_blocked(s, cx), cx);
            return col().child(card1("darkbloom-activity-offline", t, d, check, cx));
        };
        let window = self.db_strip(
            "darkbloom-insights-win",
            &[(false, "7d"), (true, "30d")],
            self.darkbloom.insights_30d,
            |state| &mut state.insights_30d,
            true,
            cx,
        );
        let hdr_r = btn_pair(window, db_g(C::Console, cx)).into_any_element();
        let ht = "Live Monitor · Settled Earnings & Insights";
        let hs = Some("Read-only cloak_darkbloom_earnings (0% cut).".into());
        let mut out = col().child(header_bar(ht, hs, Some(hdr_r), cx));
        if !jb(obj(st, "daemon"), "linked") {
            let d = "Link a free Darkbloom account to view 7d/30d earnings.";
            out = out.child(kv_group(
                "darkbloom-activity-unlinked",
                [("Account Not Linked", d, "Not linked")],
                cx,
            ));
        } else if self.break_ui_mode(cx) == BreakUiMode::Normal
            && let Some(err) = &tel.earnings_error
        {
            out = out.child(db_warning("Cloud earnings unavailable", err.clone(), cx));
        } else if let Some(earn) = tel.earnings.as_ref() {
            out = self.append_earnings(out, earn, cx);
        } else {
            let d = "Click Refresh Local Service to load insights.";
            out = out.child(kv_group(
                "darkbloom-earnings-pending",
                [("Earnings Not Loaded", d, "Pending")],
                cx,
            ));
        }
        out.child(self.render_live_monitor(st, cx))
    }

    fn append_earnings(&self, mut out: Div, earn: &Value, cx: &mut Cx) -> Div {
        let cloud = obj(earn, "cloud");
        let cerr = js(cloud, "error").map(|s| redact_diagnostic_text(&s));
        if !jb(cloud, "linked") {
            let d = cerr.unwrap_or_else(|| "Sign in to Darkbloom to sync settled earnings.".into());
            return out.child(db_warning("Darkbloom session required", d, cx));
        }
        if let Some(c) = cerr {
            out = out.child(db_warning("Darkbloom session note", c, cx));
        }
        let win = js(earn, "window")
            .unwrap_or_else(|| pick(self.darkbloom.insights_30d, "30d", "7d").into());
        let ins = earn.get("insights").filter(|x| x.is_object());
        let (tot, jobs, pr, cp, days) = ins.map(summarize_insights).unwrap_or_default();
        let usd = |k: &str| ju(cloud, k).map_or("—".into(), format_usd_micros);
        let st_n = ju(cloud, "settledRecords").map_or("Settled".into(), |n| {
            human_plural(n as usize, "job", "jobs")
        });
        let mac_s = pick(
            ins.is_some(),
            format!("{} out tok", fmt_tok(cp)),
            "Local 24h".into(),
        );
        let ms = [
            (
                "Payout Balance",
                usd("balanceMicroUsd"),
                "Auto-accrued".into(),
            ),
            ("Last 7 Days", usd("weekMicroUsd"), "Cloud 7d".into()),
            ("Lifetime", usd("lifetimeMicroUsd"), st_n),
            ("This Mac (24h)", usd("localDayMicroUsd"), mac_s),
        ];
        out = out.child(metrics_rows(ms, cx));
        if ins.is_some() {
            let max_d = pick(win == "30d", 14, 7);
            let jl = human_plural(jobs as usize, "job", "jobs");
            let tot_s = format!("{jl} · {} in · {} out", fmt_tok(pr), fmt_tok(cp));
            let mut kvs = vec![(
                format!("{win} Insights Totals"),
                tot_s,
                format_usd_micros(tot),
            )];
            for d in days.iter().take(max_d) {
                let dt = vs(d, &["id", "date"]).unwrap_or_else(|| "day".into());
                let dj = human_plural(ju(d, "jobs").unwrap_or(0) as usize, "job", "jobs");
                let dc = fmt_tok(ju(d, "completionTokens").unwrap_or(0));
                kvs.push((
                    dt,
                    format!("{dj} · {dc} out"),
                    format_usd_micros(ins_micros(d)),
                ));
            }
            if days.len() > max_d {
                let ed = format!(
                    "All {} included in {win} totals.",
                    cloak_ui_kit::human_plural(days.len(), "day", "days")
                );
                kvs.push((
                    "Earlier Days".into(),
                    ed,
                    format!("+{}d", days.len() - max_d),
                ));
            }
            out = out.child(kv_group("darkbloom-insights-rows", kvs, cx));
        } else {
            let r = [(
                format!("{win} Insights"),
                "Not returned by daemon.",
                "Unavailable",
            )];
            out = out.child(kv_group("darkbloom-insights-unavailable", r, cx));
        }
        let mach = arr(cloud, "machines");
        if !mach.is_empty() {
            let fleet = mach.iter().take(10).map(|m| {
                let life =
                    || ju(m, "lifetimeMicroUsd").map(|v| format!("{} life", format_usd_micros(v)));
                let reqs = || {
                    vu(m, &["requests24h", "requests_24h"])
                        .map_or("—".into(), |r| format!("{r} reqs"))
                };
                let val = ju(m, "dayMicroUsd")
                    .map(|v| format!("{}/24h", format_usd_micros(v)))
                    .or_else(life)
                    .unwrap_or_else(reqs);
                let chip = text_or(m, "chip", "Apple Silicon");
                let mn = human_plural(arr(m, "models").len(), "model", "models");
                let st = text_or(m, "status", "unknown");
                let nm = end_truncate(&text_or(m, "name", "Unnamed Mac"), 40);
                (nm, format!("{chip} · {mn} · {st}"), val)
            });
            let ft = format!("My Darkbloom Fleet ({})", mach.len());
            out = out.child(section_kv("darkbloom-fleet-rows", ft, None, fleet, cx));
        }
        if let Some(hist) = earn.get("requestHistory").filter(|h| h.is_object()) {
            let flts = &[(0, "All"), (1, "Settled"), (2, "Completed"), (3, "Failed")];
            let strip = self.db_strip(
                "darkbloom-req-filter",
                flts,
                self.darkbloom.activity_filter,
                |state| &mut state.activity_filter,
                false,
                cx,
            );
            let rd = "Metadata only — prompts never stored.";
            let mut rows = vec![row_sub("Recent Local Requests", rd, strip, cx)];
            let recent = arr(hist, "records").iter().take(40);
            let filtered = recent.filter_map(|record| {
                let outcome = text_or(record, "outcome", "unknown");
                let matches = match self.darkbloom.activity_filter {
                    1 => outcome.eq_ignore_ascii_case("settled"),
                    2 => outcome.eq_ignore_ascii_case("completed"),
                    3 => {
                        outcome.eq_ignore_ascii_case("failed")
                            || outcome.eq_ignore_ascii_case("cancelled")
                    }
                    _ => true,
                };
                matches.then_some((record, outcome))
            });
            for (record, outcome) in filtered.take(15) {
                let duration =
                    ju(record, "durationMs").map_or(String::new(), |ms| format!(" · {ms} ms"));
                let input = ju(record, "inputTokens").unwrap_or(0);
                let output = ju(record, "outputTokens").unwrap_or(0);
                let detail = format!("{input} in · {output} out{duration} · {outcome}");
                let value = ju(record, "earningsMicroUsd").map_or(outcome, format_usd_micros);
                let name = end_truncate(&text_or(record, "model", "Unknown"), 42);
                rows.push(kv_sub(name, detail, value, cx));
            }
            if rows.len() == 1 {
                let detail = "No local requests match this filter.";
                rows.push(kv_sub("No matching requests", detail, "0", cx));
            }
            out = out.child(grouped_rows("darkbloom-req-history", rows, cx));
        } else {
            let r = [(
                "Recent Local Requests",
                "Local request history was not returned by Darkbloom.",
                "Unavailable",
            )];
            out = out.child(kv_group("darkbloom-req-unavailable", r, cx));
        }
        out
    }

    fn render_live_monitor(&self, st: &Value, cx: &App) -> Div {
        let d = obj(st, "daemon");
        let (act, met) = (obj(d, "activity"), obj(d, "metrics"));
        let am = arr(act, "models");
        let sm = |k: &str| {
            (!am.is_empty()).then(|| {
                am.iter()
                    .filter_map(|x| ju(x, k))
                    .fold(0u64, u64::saturating_add)
            })
        };
        let ds = text_or(d, "state", "stopped");
        let ps = text_or(d, "providerStatus", "local");
        let health = pick(ds == "running", "Healthy", &ds).to_owned();
        let mut rows = Vec::new();
        let mut add = |title: &'static str, detail: String, value: String| {
            rows.push(kv_sub(title, detail, value, cx));
        };
        add(
            "Daemon Health",
            format!("State: {ds} · Provider: {ps}"),
            health,
        );
        if let Some(rate) = jf(met, "tokensPerSecond").or_else(|| jf(met, "tps")) {
            let speed = format!("{rate:.1} tok/s");
            add("Throughput", "Observed inference rate".into(), speed);
        }
        let reqs = vu(met, &["requestsServed", "totalRequests"])
            .or_else(|| vu(act, &["requests", "countedRequests"]));
        if let Some(sv) = reqs {
            let ac = sm("running")
                .or_else(|| vu(met, &["activeRequests", "inFlight"]))
                .unwrap_or(0);
            let wt = sm("waiting").unwrap_or(0);
            let detail = format!("{ac} active · {wt} waiting");
            add("Session Requests", detail, sv.to_string());
        }
        if let Some(tok) = vu(act, &["processedOutputTokens", "processedTokens", "tokens"]) {
            let ci = fmt_tok(ju(act, "cachedInputTokens").unwrap_or(0));
            add(
                "Session Output Tokens",
                format!("Cached: {ci}"),
                fmt_tok(tok),
            );
        }
        if let Some(amount) = ju(act, "earningsMicroUsd").filter(|amount| *amount > 0) {
            let settled = format_usd_micros(amount);
            add("Session Settled", "Settled this session".into(), settled);
        }
        if let Some(u) = jf(met, "uptimeSeconds").filter(|u| *u >= 1.0 && *u < 1e11) {
            let m: u64 = format!("{:.0}", (u / 60.0).floor()).parse().unwrap_or(0);
            let up = pick(m >= 60, format!("{}h {}m", m / 60, m % 60), format!("{m}m"));
            add("Session Uptime", "Active daemon uptime".into(), up);
        }
        let title = "Live Session Monitor";
        action_group("darkbloom-live-monitor", title, None, rows, cx)
    }

    fn render_hardware_tab(
        &self,
        s: &AppSession,
        tel: &DarkbloomTelemetry,
        lease: &DarkbloomLease,
        cx: &mut Cx,
    ) -> Div {
        let st = tel.status.as_ref();
        let mut out = col();
        if let Some(hw) = tel.hardware.as_ref() {
            let cool = self.render_cooling(hw, tel.cooling.as_ref(), cx);
            out = out.child(self.render_hw_strip(hw, cx)).child(cool);
        } else {
            let is_normal = self.break_ui_mode(cx) == BreakUiMode::Normal;
            let d = if st.is_some_and(st_run) {
                let e = is_normal.then(|| tel.hardware_error.clone()).flatten();
                e.unwrap_or_else(|| "No hardware counters returned.".into())
            } else {
                "GPU, power, DRAM, and fan counters come from loopback API.".into()
            };
            let check = db_b(C::Refresh(3, false), self.refresh_blocked(s, cx), cx);
            let title = "Apple Silicon Telemetry Unavailable";
            out = out.child(card1("darkbloom-hw-offline", title, d, check, cx));
        }
        let ep = st
            .and_then(|v| js(obj(v, "daemon"), "endpointBaseUrl"))
            .and_then(|r| sanitize_loopback_endpoint(&r));
        let ep_t = "Local Loopback OpenAI Endpoint";
        let ep_row = match ep {
            Some(u) => {
                let d = format!("{} · Loopback-only (127.0.0.1)", middle_truncate(&u, 48));
                row_sub(ep_t, d, db_b(C::Copy(2, u), s.locked, cx), cx)
            }
            None => kv_sub(
                ep_t,
                "Appears once local daemon connects.",
                "Not connected",
                cx,
            ),
        };
        let auth = "Control Auth Token|Owner-only connection.json (symlinks rejected, process ID checked).|Redacted";
        let cli = "Terminal Diagnostics|`darkbloom status` · `darkbloom doctor` · `darkbloom fan status`|Local CLI";
        let rows = [ep_row, info_row(auth, cx), info_row(cli, cx)];
        out.child(self.render_hw_controls(s, st, lease, cx))
            .child(sec(5, rows, cx))
    }

    fn render_cooling(&self, hw: &Value, cool: Option<&Value>, cx: &App) -> Div {
        let mut rows = Vec::new();
        if let Some(c) = cool {
            let tv = jf(c, "temperature")
                .or_else(|| jf(c, "tempC"))
                .filter(|t| *t > 0.0 && *t < 150.0);
            let temp = tv.map_or("—".into(), |t| format!("{t:.1}°C"));
            let mode = if jb(c, "enabled") {
                "Custom".into()
            } else {
                text_or(c, "mode", "auto")
            };
            let th = text_or(obj(obj(hw, "sample"), "thermal"), "state", "unknown");
            let sup = pick(jb(c, "supported"), "Yes", "No");
            let sub = format!("Supported: {sup} · Thermal: {th}");
            let reading = format!("{temp} · {mode}");
            rows.push(kv_sub("Thermal & Fan Telemetry", sub, reading, cx));
            for (ix, fan) in arr(c, "fans").iter().take(8).enumerate() {
                let rv = jf(fan, "rpm").unwrap_or(0.0).clamp(0.0, 50_000.0);
                let mv = jf(fan, "maxRpm")
                    .filter(|m| *m > 0.0)
                    .map(|m| m.min(50_000.0));
                let p = mv.map_or(0, |m| pct((rv / m).clamp(0.0, 1.0)));
                let rpm = mv.map_or_else(
                    || format!("{rv:.0} RPM"),
                    |m| format!("{rv:.0} / {m:.0} RPM"),
                );
                let fnm = end_truncate(&text_or(fan, "name", "Fan"), 32);
                let lbl = div().text_xs().font_medium().child(fnm);
                let hdr = wrap_bar()
                    .justify_between()
                    .child(lbl)
                    .child(quiet_value(rpm, cx));
                let row = v_flex()
                    .id(format!("darkbloom-fan-{ix}"))
                    .w_full()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .child(hdr)
                    .child(progress_bar(p, cx));
                rows.push(row.into_any_element());
            }
            if let Some(err) = js(c, "error") {
                let detail = redact_diagnostic_text(&err);
                rows.push(kv_sub("Cooling Note", detail, "Notice", cx));
            }
        } else {
            let missing = "Cooling & Fans|Fan telemetry not reported.|Unavailable";
            rows.push(info_row(missing, cx));
        }
        sec(6, rows, cx)
    }

    fn render_hw_controls(
        &self,
        s: &AppSession,
        st: Option<&Value>,
        lease: &DarkbloomLease,
        cx: &mut Cx,
    ) -> Div {
        let (cfg, lk, cap) = (
            &self.darkbloom.settings,
            s.locked,
            self.darkbloom.max_ram_cap_gb(),
        );
        let shown_i = cfg.idle_max_ram_gb.min(cap);
        let eff_i = pick(cfg.idle_max_ram_gb == 0, cap, shown_i);
        let i_lbl = pick(
            cfg.idle_max_ram_gb == 0,
            format!("Auto ({cap} GB)"),
            format!("{shown_i} / {cap} GB"),
        );
        let act = st.and_then(|v| jf(obj(obj(v, "daemon"), "memory"), "activeGb"));
        let act_r = act.map_or("0.0 GB".into(), |a| format!("{a:.1} GB"));
        let mut sr = vec![self.db_bool(SCHEDULE, lk, cx)];
        if cfg.schedule_enabled {
            let days = row_wrap().children(DAYS.iter().map(|&id| {
                let on = cfg.schedule_days.iter().any(|d| d == id);
                let last = on && cfg.schedule_days.len() <= 1;
                db_s(C::Day(id), on, lk || last, cx)
            }));
            let (sh, eh) = (cfg.schedule_start_hour, cfg.schedule_end_hour);
            let weekdays = cfg.schedule_days.join(", ");
            let ws = format!("{} to {} ({weekdays})", fmt_h(sh), fmt_h(eh));
            let detail = "Editing the schedule replaces all windows with one whole-hour window.";
            sr.push(row_sub("Schedule Days", detail, days, cx));
            sr.push(self.db_hours(false, "Serving Window", ws, (sh, eh), lk, cx));
        }
        sr.push(self.db_bool(IDLE_UNLOAD, lk, cx));
        if cfg.idle_unload_enabled {
            let uo = &[
                (15, "15 min"),
                (30, "30 min"),
                (60, "60 min"),
                (120, "2 hr"),
            ];
            let set = |c: &mut DarkbloomUiSettings, v| {
                c.idle_unload_enabled = true;
                c.idle_unload_minutes = v;
            };
            let timeout = "darkbloom-hw-unload|Idle Unload Timeout|Inactivity before unloading.";
            sr.push(self.db_choice(timeout, uo, (cfg.idle_unload_minutes, lk), set, cx));
        }
        sr.push(self.db_bool(AUTO_UPDATE, lk, cx));
        sr.push(self.db_bool(PRELOAD, lk, cx));
        let norm = self.break_ui_mode(cx) == BreakUiMode::Normal;
        let connected = norm && self.darkbloom.is_live_connected();
        let dirty = self.darkbloom.has_unsaved_changes();
        let ctrl_busy = self.darkbloom.control.busy;
        let probe_busy = self.darkbloom.probe.busy;
        let has_conflict = norm && self.darkbloom.settings_apply_conflict.is_some();
        let pending_sync = norm && self.darkbloom.pending_settings_sync_from_rev.is_some();
        let can_save_daemon =
            norm && !lk && !ctrl_busy && !probe_busy && connected && !has_conflict && dirty;
        let sync_sub = if has_conflict {
            "Daemon settings changed outside Cloak — reload daemon settings before saving.".into()
        } else if !norm {
            "BreakUI preview mode — saving disabled.".into()
        } else if !connected {
            "Connect to your local Darkbloom daemon on 127.0.0.1 to sync provider.toml.".into()
        } else if dirty {
            let fs = self.darkbloom.dirty_field_labels().join(", ");
            match &self.darkbloom.synced_settings_revision {
                Some(rev) => format!(
                    "Unsaved edits ({fs}) · Daemon rev {}.",
                    end_truncate(rev, 20)
                ),
                None => format!("Unsaved edits ({fs}) · Daemon reports no settings revision."),
            }
        } else if pending_sync {
            "Select Refresh Local Service to check for the new Darkbloom settings revision.".into()
        } else {
            match &self.darkbloom.synced_settings_revision {
                Some(rev) => format!(
                    "Supported settings synced with Darkbloom (rev {}).",
                    end_truncate(rev, 24)
                ),
                None => "Connected to loopback daemon; local Cloak settings are up to date.".into(),
            }
        };
        let mut sync_acts = row_wrap();
        if has_conflict {
            sync_acts = sync_acts.child(status_pill("Conflict", T::SecurityOrange, cx));
        } else if dirty {
            sync_acts = sync_acts
                .child(status_pill("Unsaved changes", T::SecurityOrange, cx))
                .child(db_b(C::DiscardDraft(1), lk || ctrl_busy, cx));
        } else if connected && pending_sync {
            sync_acts = sync_acts.child(status_pill("Waiting for revision", T::InfoBlue, cx));
        } else if connected && self.darkbloom.synced_settings_revision.is_some() {
            sync_acts = sync_acts.child(status_pill("Synced", T::LiveGreen, cx));
        }
        sync_acts = sync_acts.child(db_p(C::SaveToDaemon(1, ctrl_busy), !can_save_daemon, cx));
        sr.push(row_sub(
            "Save supported settings and local preferences",
            sync_sub,
            sync_acts,
            cx,
        ));
        let ic = self.db_ram(false, 4, (shown_i, cap, lk), i_lbl, cx);
        let co = &[(25, "25%"), (50, "50%"), (75, "75%"), (100, "100%")];
        let io = &[(2, "2m"), (5, "5m"), (10, "10m"), (15, "15m"), (30, "30m")];
        let id_sub = format!(
            "Active memory {act_r} · {} · Local preference only.",
            lease.badge
        );
        let compute = "darkbloom-hw-idle-compute|Idle Compute Cap|Preferred GPU use while idle.";
        let after = "darkbloom-hw-idle-after|Idle After|Preferred idle delay.";
        let set_compute = |draft: &mut DarkbloomUiSettings, pct| draft.idle_compute_pct = pct;
        let set_after =
            |draft: &mut DarkbloomUiSettings, minutes| draft.idle_after_minutes = minutes;
        let r_co = self.db_choice(compute, co, (cfg.idle_compute_pct, lk), set_compute, cx);
        let r_io = self.db_choice(after, io, (cfg.idle_after_minutes, lk), set_after, cx);
        let mut qr = vec![
            row_sub("Idle Max RAM Cap", id_sub, ic, cx),
            r_co,
            r_io,
            self.db_bool(IN_USE, lk, cx),
        ];
        if cfg.in_use_serve {
            let shown_u = cfg.in_use_max_ram_gb.min(eff_i);
            let ul = format!("{shown_u} / {eff_i} GB");
            let uc = self.db_ram(true, 2, (shown_u, eff_i, lk), ul, cx);
            let d = format!("Clamped to {eff_i} GB idle cap.");
            qr.push(row_sub("In-Use Max RAM Cap", d, uc, cx));
        }
        qr.push(self.db_bool(PAUSE_BATTERY, lk, cx));
        qr.push(self.db_bool(PAUSE_THERMAL, lk, cx));
        qr.push(self.db_bool(QUIET_HOURS, lk, cx));
        if cfg.quiet_hours_enabled {
            let sub = "Cloak automatically pauses Darkbloom during these hours.".into();
            let qh = (cfg.quiet_start_hour, cfg.quiet_end_hour);
            qr.push(self.db_hours(true, "Quiet Hours Window", sub, qh, lk, cx));
        }
        if *cfg != DarkbloomUiSettings::default() {
            let (t, d) = (
                "Reset Darkbloom Controls & Limits",
                "Restores default mode, RAM caps, and schedule.",
            );
            qr.push(row_sub(t, d, db_b(C::Reset, lk, cx), cx));
        }
        col().child(sec(7, sr, cx)).child(sec(8, qr, cx))
    }
}
