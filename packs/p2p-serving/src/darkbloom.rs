//! Non-UI Darkbloom runtime: `0600` field-scoped settings persistence, loopback `127.0.0.1`
//! control API client, `cloak_darkbloom_*` MCP probing, `MemoryGovernor` lease evaluation,
//! QoS auto-pause evaluator, and posture teardown.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use chrono::Timelike as _;
use cloak_core::app_platform::{DomainMcpCallContext, read_bounded_json};
use cloak_core::darkbloom_host::{HostPowerThermal, sample_host_power_thermal};
use cloak_core::darkbloom_mcp::{
    ConnectionFile, LoopbackHttpLimits, dispatch_darkbloom_mcp_tool,
    dispatch_darkbloom_mcp_tool_with_action_check, load_connection, loopback_http_request_checked,
    map_darkbloom_http_error,
};
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{reject_symlink_path, write_owner_only_atomically};
use cloak_pack_sdk::json_util::{arr, jb, jf, js, ju, obj, text_or, vb, vs};
use cloak_pack_sdk::path_safety::{end_truncate, format_usd_micros, plural};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use uuid::Uuid;

pub const DARKBLOOM_SETTINGS_FILE: &str = "darkbloom_ui_settings.json";
pub const DARKBLOOM_DAYS: &[&str] = &["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const MAX_LOOPBACK_HTTP_BYTES: usize = 2 * 1024 * 1024;
const LOOPBACK_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const LOOPBACK_IO_TIMEOUT: Duration = Duration::from_secs(5);

pub type DaemonError = (u16, &'static str, String);
pub type CanSend = Arc<dyn Fn() -> bool + Send + Sync>;

fn pick<T>(cond: bool, t: T, f: T) -> T {
    if cond { t } else { f }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DarkbloomServingMode {
    #[default]
    Off,
    Local,
    Earn,
}

impl DarkbloomServingMode {
    pub const ALL: &'static [Self] = &[Self::Off, Self::Local, Self::Earn];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Local => "Local",
            Self::Earn => "Earn",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApOp {
    Pause,
    Resume,
    Sync,
    Disable,
    Pin(String),
    Unpin(String),
}

impl ApOp {
    pub fn wire(&self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Pause => ("pause", "Pause", "ap-pause-resume"),
            Self::Resume => ("resume", "Resume", "ap-pause-resume"),
            Self::Sync => ("sync", "Sync Pool", "ap-sync"),
            Self::Disable => ("disable", "Disable", "ap-disable"),
            Self::Pin(_) => ("pin", "Pin", "ap-pin"),
            Self::Unpin(_) => ("unpin", "Unpin", "ap-unpin"),
        }
    }

    pub fn needs_net(&self, dl: bool) -> bool {
        let net = matches!(self, Self::Resume | Self::Sync);
        net || (matches!(self, Self::Pin(_)) && !dl)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DarkbloomUiSettings {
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
            schedule_days: DARKBLOOM_DAYS[..5].iter().map(|&d| d.into()).collect(),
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

pub fn ordered_days(days: &[String]) -> Vec<String> {
    DARKBLOOM_DAYS
        .iter()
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

    pub fn unload_label(&self) -> String {
        let m = self.idle_unload_minutes;
        if !self.idle_unload_enabled || m == 0 {
            "Always loaded".into()
        } else if m >= 60 && m.is_multiple_of(60) {
            format!("{} hr", m / 60)
        } else {
            format!("{m} min")
        }
    }

    pub fn toggle_day(&mut self, day: &str) {
        if let Some(p) = self.schedule_days.iter().position(|x| x == day) {
            if self.schedule_days.len() > 1 {
                self.schedule_days.remove(p);
            }
        } else {
            self.schedule_days.push(day.to_owned());
        }
    }

    pub fn step_hour(&mut self, q: bool, st: bool, d: u8) {
        let s = match (q, st) {
            (false, true) => &mut self.schedule_start_hour,
            (false, false) => &mut self.schedule_end_hour,
            (true, true) => &mut self.quiet_start_hour,
            (true, false) => &mut self.quiet_end_hour,
        };
        *s = (*s + d) % 24;
    }

    pub fn step_ram(&mut self, iu: bool, delta: Option<i16>, cap: u16) -> String {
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
        let p = dir.join(DARKBLOOM_SETTINGS_FILE);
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

    pub fn save_field_scoped_merge_with_daemon(
        dir: &Path,
        base: &Self,
        draft: &Self,
        daemon_base: Option<&DarkbloomDaemonSettings>,
        pending: bool,
        max_cap_gb: u16,
    ) -> Result<Self, String> {
        let p = dir.join(DARKBLOOM_SETTINGS_FILE);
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

    pub fn copy_native_from(&mut self, source: &Self) {
        self.schedule_enabled = source.schedule_enabled;
        self.schedule_days.clone_from(&source.schedule_days);
        self.schedule_start_hour = source.schedule_start_hour;
        self.schedule_end_hour = source.schedule_end_hour;
        self.idle_unload_enabled = source.idle_unload_enabled;
        self.idle_unload_minutes = source.idle_unload_minutes;
        self.auto_update = source.auto_update;
        self.startup_preload = source.startup_preload;
    }

    pub fn same_schedule(&self, other: &Self) -> bool {
        self.schedule_enabled == other.schedule_enabled
            && self.schedule_days == other.schedule_days
            && self.schedule_start_hour == other.schedule_start_hour
            && self.schedule_end_hour == other.schedule_end_hour
    }

    pub fn same_unload(&self, other: &Self) -> bool {
        self.idle_unload_enabled == other.idle_unload_enabled
            && self.idle_unload_minutes == other.idle_unload_minutes
    }

    pub fn native_daemon_fields_eq(&self, other: &Self) -> bool {
        self.same_schedule(other)
            && self.same_unload(other)
            && self.auto_update == other.auto_update
            && self.startup_preload == other.startup_preload
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DarkbloomDaemonSettings {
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
    pub fn apply_to(&self, dst: &mut DarkbloomUiSettings, max_cap_gb: u16) {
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

#[derive(Debug, Clone, PartialEq)]
pub struct DarkbloomActiveOp {
    pub id: String,
    pub action: String,
    pub state: String,
    pub model: Option<String>,
    pub progress: Option<f64>,
    pub verification_url: Option<String>,
    pub user_code: Option<String>,
    pub message: Option<String>,
}

pub struct DarkbloomProbeOutcome {
    pub telemetry: DarkbloomTelemetry,
    pub daemon_settings: Option<DarkbloomDaemonSettings>,
    pub active_operations: Vec<DarkbloomActiveOp>,
    pub host_power: HostPowerThermal,
    pub op_result: Option<Result<(), String>>,
    pub err: Option<(u16, String, String)>,
    pub timestamp: String,
}

pub enum SettingsApplyOutcome {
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

pub struct SettingsApplyRequest {
    pub dir: PathBuf,
    pub home: PathBuf,
    pub ctx: DomainMcpCallContext,
    pub base: DarkbloomUiSettings,
    pub draft: DarkbloomUiSettings,
    pub expected_rev: Option<String>,
    pub known_name: Option<String>,
    pub max_cap_gb: u16,
    pub cancel: Arc<AtomicBool>,
    pub can_send: CanSend,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseKind {
    Running(bool),
    Starting,
    Paused,
    Idle,
    /// `0` = not checked, `1` = connection file rejected, `2` = installed/stopped, `3` = not installed.
    Unavailable(u8),
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseTone {
    Neutral,
    InfoBlue,
    LiveGreen,
    SecurityOrange,
    ErrorRed,
}

#[derive(Debug, Clone)]
pub struct DarkbloomLease {
    pub kind: LeaseKind,
    pub badge: &'static str,
    pub tone: LeaseTone,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct DarkbloomModelEntry {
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
    pub fn status(&self, row: bool) -> &'static str {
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

    pub fn earn(&self, ok: bool) -> Option<String> {
        let u = self.chip_median_micro_usd_day.filter(|v| ok && *v > 0)?;
        Some(format!("~{}/day", format_usd_micros(u)))
    }

    pub fn pool(&self) -> Option<&'static str> {
        self.pinned
            .then_some("Pinned")
            .or(self.in_autopilot_pool.then_some("In pool"))
    }

    pub fn sub(&self, ok: bool, full: bool) -> String {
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
pub struct DarkbloomTelemetry {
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

pub fn st_run(v: &Value) -> bool {
    jb(v, "daemonRunning")
}

pub fn st_pin(v: &Value) -> Option<f64> {
    jf(obj(obj(v, "daemon"), "memory"), "pinBudgetGb")
}

pub fn st_pair(v: &Value) -> Option<String> {
    let p = obj(v, "daemon").get("pair").filter(|x| !x.is_null())?;
    let model = text_or(p, "model", "Cluster model");
    let state = text_or(p, "state", "paired");
    let role = pick(jb(p, "leads"), "Lead Mac", "Worker Mac");
    Some(format!("{model} · {state} ({role})"))
}

pub fn active_model_names(models: &[Value], empty: &str) -> String {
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

pub fn pool_counts(autopilot: &Value) -> (usize, usize) {
    let count = |key| arr(autopilot, key).iter().filter_map(Value::as_str).count();
    (count("selected"), count("pinned"))
}

pub fn st_strs(v: &Value, k: &str) -> Vec<String> {
    arr(v, k)
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

pub fn is_dev_channel(fixture: bool) -> bool {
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
        if cfg!(target_os = "macos")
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

pub fn is_unavail(c: &str) -> bool {
    matches!(
        c,
        "darkbloom_not_running" | "darkbloom_connection_unsafe" | "darkbloom_connection_invalid"
    )
}

pub fn fmt_h(h: u8) -> String {
    format!("{:02}:00", h % 24)
}

pub fn pct(r: f64) -> u64 {
    if !r.is_finite() || r <= 0.0 {
        return 0;
    }
    let s = format!("{:.0}", r.clamp(0.0, 1.0) * 100.0);
    s.parse().unwrap_or(0).min(100)
}

pub fn fmt_tok(n: u64) -> String {
    match n {
        1_000_000_000.. => format!("{:.1}B", (n as f64) / 1e9),
        1_000_000.. => format!("{:.1}M", (n as f64) / 1e6),
        1_000.. => format!("{:.1}K", (n as f64) / 1e3),
        _ => n.to_string(),
    }
}

pub fn fmt_ctx(n: u64) -> Option<String> {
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

pub fn ins_micros(o: &Value) -> u64 {
    ju(o, "totalMicroUsd").unwrap_or_else(|| {
        ju(o, "workMicroUsd")
            .unwrap_or(0)
            .saturating_add(ju(o, "baseRewardMicroUsd").unwrap_or(0))
    })
}

pub fn summarize_insights(ins: &Value) -> (u64, u64, u64, u64, Vec<&Value>) {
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

pub fn sanitize_loopback_endpoint(raw: &str) -> Option<String> {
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

pub fn evaluate_darkbloom_lease(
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
        mk(
            LeaseKind::Unavailable(code),
            "Unavailable / Not Running",
            LeaseTone::Neutral,
            detail,
        )
    };
    if let Some(r) = stale {
        return mk(
            LeaseKind::Stale,
            sb,
            LeaseTone::ErrorRed,
            format!("{sp}: {r}"),
        );
    }
    if let Some((_, code, det)) = conn_err {
        if is_unavail(code) {
            let not_run = code == "darkbloom_not_running";
            let h = pick(not_run, "Darkbloom not running", "Connection rejected");
            return unavailable(pick(not_run, 2, 1), format!("{h} · {det}"));
        }
        return mk(
            LeaseKind::Stale,
            sb,
            LeaseTone::ErrorRed,
            format!("{sp}: {code}: {det}"),
        );
    }
    let Some(st) = status else {
        return unavailable(
            0,
            "Local Darkbloom not checked yet · Click Refresh Local Service.".into(),
        );
    };
    let (ag, d) = (obj(st, "actionGraph"), obj(st, "daemon"));
    if !st_run(st) {
        let inst = jb(st, "installed");
        let fb = pick(
            inst,
            "Installed, control service stopped.",
            "Install Apple-signed Darkbloom.",
        );
        let det = arr(ag, "blockers")
            .first()
            .and_then(|b| js(b, "detail"))
            .unwrap_or_else(|| fb.into());
        return unavailable(pick(inst, 2, 3), det);
    }
    let state = text_or(d, "state", "stopped").to_ascii_lowercase();
    if matches!(state.as_str(), "paused" | "yielded" | "preempted") {
        let msg = js(d, "readiness").unwrap_or_else(|| format!("Darkbloom reports {state}."));
        return mk(LeaseKind::Paused, "Paused", LeaseTone::SecurityOrange, msg);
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
        return mk(kind, badge, LeaseTone::SecurityOrange, msg);
    }
    if state == "starting" {
        return mk(
            LeaseKind::Starting,
            "Starting",
            LeaseTone::InfoBlue,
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
        return mk(
            LeaseKind::Running(earn),
            b,
            LeaseTone::LiveGreen,
            format!("{b} ({mt}){ram}."),
        );
    }
    let cnt = ju(ag, "downloadedModelCount").unwrap_or(0) as usize;
    let dl = plural(cnt, "downloaded model", "downloaded models");
    let cap = pin.map_or(String::new(), |p| format!(" · {p:.1} GB pin cap"));
    mk(
        LeaseKind::Idle,
        "Connected · Idle",
        LeaseTone::InfoBlue,
        format!("Darkbloom reports {state} ({dl}{cap})."),
    )
}

pub fn parse_models(
    v: &Value,
    ap: &Value,
    net_ok: bool,
) -> (Vec<DarkbloomModelEntry>, Option<f64>) {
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

fn parse_hour_hhmm(raw: &str) -> Option<u8> {
    let head = raw.trim().split(':').next()?.trim();
    if head.is_empty() || head.len() > 2 || !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    head.parse::<u8>().ok().filter(|&h| h < 24)
}

pub fn parse_daemon_settings(state: &Value) -> Option<DarkbloomDaemonSettings> {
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

pub fn redacted_error((_, _, message): DaemonError) -> String {
    redact_diagnostic_text(&message)
}

fn daemon_pid(status: &Value) -> Option<u32> {
    ju(obj(status, "daemon"), "pid")?.try_into().ok()
}

fn read_daemon_state(
    conn: &ConnectionFile,
    cancel: &AtomicBool,
    can_send: &dyn Fn() -> bool,
) -> Result<Value, DaemonError> {
    loopback_control_json(conn, "GET", "/control/v1/state", None, cancel, can_send)
}

fn load_verified_loopback_conn(
    home: &Path,
    expected_pid: u32,
) -> Result<ConnectionFile, DaemonError> {
    if expected_pid == 0 {
        return Err((
            502,
            "darkbloom_connection_invalid",
            "Missing verified Darkbloom daemon PID.".into(),
        ));
    }
    let conn = load_connection(home)?;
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

pub fn action_state(action: &Value, token: &str, label: &str) -> Result<String, (String, String)> {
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

pub fn action_succeeded(state: &str) -> bool {
    matches!(state, "succeeded" | "completed" | "done" | "ok" | "applied")
}

fn loopback_control_json(
    conn: &ConnectionFile,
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

fn connect_live_daemon(
    home: &Path,
    ctx: &DomainMcpCallContext,
    offline_msg: &str,
    can_send: &dyn Fn() -> bool,
) -> Result<ConnectionFile, String> {
    let status = dispatch_darkbloom_mcp_tool_with_action_check(
        home,
        "cloak_darkbloom_status",
        &json!({}),
        ctx,
        can_send,
    )
    .map_err(redacted_error)?;
    if !st_run(&status) {
        return Err(offline_msg.into());
    }
    let pid = daemon_pid(&status).ok_or("Darkbloom status missing live daemon PID.")?;
    load_verified_loopback_conn(home, pid).map_err(redacted_error)
}

pub fn apply_darkbloom_settings_blocking(
    req: SettingsApplyRequest,
) -> Result<SettingsApplyOutcome, String> {
    let (dir, home, ctx) = (&req.dir, &req.home, &req.ctx);
    let (base, draft, max_cap_gb) = (&req.base, &req.draft, req.max_cap_gb);
    let can_send = req.can_send.as_ref();
    let check_cancel = || {
        can_send()
            .then_some(())
            .ok_or_else(|| "Settings apply cancelled.".to_owned())
    };
    check_cancel()?;
    let offline =
        "Darkbloom local daemon is not running on 127.0.0.1. Start Darkbloom and refresh.";
    let conn = connect_live_daemon(home, ctx, offline, can_send)?;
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
        let live_rev = end_truncate(&live_ds.revision, 20);
        let detail = match req.expected_rev.as_deref() {
            Some(exp) => format!(
                "Darkbloom settings changed outside Cloak (expected revision {}, \
                 live daemon is {live_rev}). Click Refresh or Reload Daemon Settings before saving.",
                end_truncate(exp, 20),
            ),
            None => format!(
                "Live Darkbloom daemon is at revision {live_rev}, but Cloak had not synced daemon \
                 settings yet. Click Refresh before saving to avoid overwriting daemon settings.",
            ),
        };
        return Ok(SettingsApplyOutcome::Conflict {
            detail,
            live_daemon_settings: live_ds,
        });
    }
    check_cancel()?;
    let final_name: String = live_ds
        .name
        .as_deref()
        .or(req.known_name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("this-mac")
        .chars()
        .take(80)
        .collect();
    let idle_minutes = pick(draft.idle_unload_enabled, draft.idle_unload_minutes, 0);
    let action_id = Uuid::new_v4().to_string();
    let mut payload = json!({
        "id": action_id,
        "action": "settings",
        "revision": live_ds.revision,
        "name": final_name,
    });
    let settings = &live_state["settings"];
    let mut set_f = |changed: bool, dst: &str, src: &str, val: Value| {
        if changed {
            payload[dst] = val;
        } else if let Some(raw) = settings.get(src) {
            payload[dst] = raw.clone();
        }
    };
    set_f(
        !draft.same_unload(base),
        "idle_minutes",
        "idleMinutes",
        json!(idle_minutes),
    );
    set_f(
        draft.auto_update != base.auto_update,
        "auto_update",
        "autoUpdate",
        json!(draft.auto_update),
    );
    set_f(
        draft.startup_preload != base.startup_preload,
        "startup_preload",
        "startupPreload",
        json!(draft.startup_preload),
    );
    if !draft.same_schedule(base) {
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
        payload["schedule"] = json!({ "enabled": draft.schedule_enabled, "windows": windows });
    } else if let Some(raw) = settings.get("schedule") {
        payload["schedule"] = raw.clone();
    }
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
    let delays: &[u64] = pick(
        matches!(ack_state.as_str(), "running" | "queued" | "pending"),
        &[0, 100, 150, 150, 200][..],
        &[0][..],
    );
    let (mut new_daemon_settings, mut op_done, mut revision_changed) = (None, false, false);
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
            let scrub = |keys: &[&str], lim| {
                vs(op, keys).map(|s| end_truncate(&scrub_conn_text(&s, token), lim))
            };
            Some(DarkbloomActiveOp {
                id: js(op, "id")?,
                action: js(op, "action").unwrap_or_else(|| "operation".into()),
                state: state_str,
                model: vs(op, &["model", "modelId"]),
                progress: jf(op, "progress")
                    .filter(|p| p.is_finite())
                    .map(|p| pick(p > 1.0, p / 100.0, p).clamp(0.0, 1.0)),
                verification_url: vs(op, &["verificationUrl", "verification_url", "url"])
                    .filter(|u| u.starts_with("https://")),
                user_code: scrub(&["userCode", "user_code", "code"], 32),
                message: scrub(&["message", "phase", "detail"], 140),
            })
        })
        .take(6)
        .collect()
}

pub fn teardown_darkbloom_for_posture_blocking(home: &Path, stop_all: bool) {
    let conn_path = home
        .join(".darkbloom")
        .join("desktop")
        .join("connection.json");
    if std::fs::symlink_metadata(&conn_path).is_err() {
        return;
    }
    let Ok(conn) = load_connection(home) else {
        return;
    };
    let (cancel, allow) = (AtomicBool::new(false), || true);
    let actions = pick(
        stop_all,
        &["autopilot_pause", "stop"][..],
        &["autopilot_pause"][..],
    );
    for action in actions {
        let body = json!({ "id": Uuid::new_v4().to_string(), "action": action });
        let _ = loopback_control_json(
            &conn,
            "POST",
            "/control/v1/actions",
            Some(&body),
            &cancel,
            &allow,
        );
    }
}

pub fn send_darkbloom_control_action_blocking(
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
    let offline =
        "Darkbloom local daemon is not running on 127.0.0.1. Click Start & Connect Darkbloom.";
    let conn = connect_live_daemon(home, ctx, offline, can_send)?;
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

pub fn evaluate_active_qos_pause(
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

pub fn fetch_darkbloom_snapshot_blocking(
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
    if let Some(data) = read(
        "cloak_darkbloom_hardware",
        json!({ "includeCooling": true }),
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

pub fn probe_darkbloom_running_blocking(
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
