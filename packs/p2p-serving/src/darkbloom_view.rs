//! Headless declarative view-model projection for `Work -> Darkbloom`.

use crate::darkbloom::{
    ApOp, DARKBLOOM_DAYS as DAYS, DarkbloomActiveOp, DarkbloomLease, DarkbloomModelEntry,
    DarkbloomServingMode, DarkbloomTelemetry, DarkbloomUiSettings, LeaseKind, LeaseTone,
    active_model_names, fmt_h, fmt_tok, ins_micros, parse_models, pct, pool_counts,
    sanitize_loopback_endpoint, st_pair, st_pin, st_run, summarize_insights,
};
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_pack_sdk::json_util::{arr, jb, jf, js, ju, obj, text_or, vs, vu};
use cloak_pack_sdk::path_safety::{end_truncate, format_usd_micros, middle_truncate, plural};
use cloak_pack_sdk::view_model::{
    ViewAction, ViewBlock, ViewBtn, ViewControl, ViewMetric, ViewPage, ViewRow, ViewRows, ViewTone,
};
use serde_json::{Value, json};

pub const DOCS_URL: &str = "https://darkbloom.dev";
pub const CONSOLE_URL: &str = "https://console.darkbloom.dev/";

pub const fn map_lease_tone(t: LeaseTone) -> ViewTone {
    match t {
        LeaseTone::LiveGreen => ViewTone::LiveGreen,
        LeaseTone::InfoBlue => ViewTone::InfoBlue,
        LeaseTone::SecurityOrange => ViewTone::SecurityOrange,
        LeaseTone::ErrorRed => ViewTone::ErrorRed,
        LeaseTone::Neutral => ViewTone::Neutral,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DarkbloomConfirm {
    EarnMode,
    SwitchModel { id: String, name: String },
    RemoveModel { id: String, name: String },
    InstallVerified,
    ExternalUrl(&'static str),
    DynamicExternalUrl(String),
}

#[derive(Debug, Clone)]
pub enum DbCmd {
    Refresh(u8, bool),
    Tab(u8, u8),
    ModelFilter(u8),
    ActivityFilter(u8),
    InsightsWin(bool),
    Settings(u8),
    LocalModels(u8),
    LocalServers,
    Funds,
    OpenAntseed,
    OpenTaskmarket,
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
    ToggleBool(u8),
    SetUnloadMins(u16),
    SetIdleCompute(u8),
    SetIdleAfter(u16),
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

impl DbCmd {
    pub fn id_label(&self) -> (String, String) {
        let refresh = "Refresh Local Service";
        let (id, lbl) = match self {
            Self::Refresh(tag, flag) => {
                let id = REFRESH_IDS
                    .get(*tag as usize)
                    .copied()
                    .unwrap_or("hw-refresh");
                let l = match tag {
                    0 => {
                        if *flag {
                            "Checking…"
                        } else {
                            refresh
                        }
                    }
                    1 | 2 => "Check Again",
                    4 => {
                        if *flag {
                            refresh
                        } else {
                            "Check Again"
                        }
                    }
                    _ => refresh,
                };
                (id, l)
            }
            Self::Tab(0, t) => {
                return (
                    format!("darkbloom-jump-tab-{t}"),
                    if *t == 1 { "Models" } else { "Hardware" }.into(),
                );
            }
            Self::Tab(1, _) => ("serve-edit-hw", "Edit in Hardware"),
            Self::Tab(4, t) => (
                "action-guide-cta",
                match t {
                    1 => "Open Models",
                    2 => "Open Activity",
                    _ => "Open Hardware",
                },
            ),
            Self::Tab(i, _) => return (format!("darkbloom-open-hw-{i}"), "Open Hardware".into()),
            Self::Settings(i)
            | Self::LocalModels(i)
            | Self::InstallVerified(i)
            | Self::EnsureDaemon(i)
            | Self::LinkAccount(i)
            | Self::AccountSignIn(i) => {
                let (pfx, lbl) = match self {
                    Self::Settings(_) => ("open-settings", "Open Settings"),
                    Self::LocalModels(_) => ("open-local", "Open Local Models"),
                    Self::InstallVerified(_) => ("install-verified", "Install Verified Darkbloom"),
                    Self::EnsureDaemon(_) => ("ensure-daemon", "Start & Connect Darkbloom"),
                    Self::LinkAccount(_) => ("link-account", "Link Account"),
                    _ => ("account-signin", "Sign In to Dashboard"),
                };
                return (format!("darkbloom-{pfx}-{i}"), lbl.into());
            }
            Self::LocalServers => ("open-servers", "Open Local Servers"),
            Self::Funds => ("nonhost-open-private-funds", "Open Private Funds"),
            Self::OpenAntseed => ("open-antseed", "Open Antseed"),
            Self::OpenTaskmarket => ("nonhost-open-taskmarket", "Open Taskmarket"),
            Self::Mode(m) => {
                let l = m.label();
                return (
                    format!("darkbloom-serving-mode-{}", l.to_ascii_lowercase()),
                    l.into(),
                );
            }
            Self::Confirm(ix) => CONFIRM_META[(*ix as usize).min(5)],
            Self::Cancel => ("confirm-cancel", "Cancel"),
            Self::Ap(op) => {
                let (_, l, id) = op.wire();
                (id, l)
            }
            Self::Pin(i, _, p) => {
                return (
                    format!("darkbloom-ap-pin-{i}"),
                    if *p { "Unpin" } else { "Pin" }.into(),
                );
            }
            Self::Validate(i, _, b) => {
                return (
                    format!("darkbloom-validate-model-{i}"),
                    if *b {
                        "Validating…"
                    } else {
                        "Validate (Dry-Run)"
                    }
                    .into(),
                );
            }
            Self::Switch(i, _, _)
            | Self::DownloadModel(i, _)
            | Self::RemoveModel(i, _, _)
            | Self::CancelOp(i, _) => {
                let (pfx, lbl) = match self {
                    Self::Switch(..) => ("switch-model", "Switch Model"),
                    Self::DownloadModel(..) => ("download-model", "Download"),
                    Self::RemoveModel(..) => ("remove-model", "Remove"),
                    _ => ("cancel-op", "Cancel"),
                };
                return (format!("darkbloom-{pfx}-{i}"), lbl.into());
            }
            Self::EnableAutopilot => ("ap-enable-live", "Enable Autopilot"),
            Self::OpenDynamicUrl(t, _) => {
                return (
                    format!("darkbloom-open-verify-url-{t}"),
                    "Open Verification Page".into(),
                );
            }
            Self::Docs(nh) => {
                if *nh {
                    ("nonhost-docs-link", "Learn about Darkbloom")
                } else {
                    ("setup-docs", "Open darkbloom.dev")
                }
            }
            Self::Console => ("console-link", "Dashboard & Payouts"),
            Self::Copy(ix, _) => COPY_META[(*ix as usize).min(2)],
            Self::Day(d) => {
                let mut c = d.chars();
                let l = c.next().map_or_else(String::new, |f| {
                    format!("{}{}", f.to_ascii_uppercase(), c.as_str())
                });
                return (format!("darkbloom-day-{d}"), l);
            }
            Self::Hour(q, s, d) => {
                let (g, e) = (
                    if *q { "quiet" } else { "sched" },
                    if *s { "start" } else { "end" },
                );
                let (st, l) = if *d == 1 {
                    ("inc", "+1h")
                } else {
                    ("dec", "-1h")
                };
                return (format!("darkbloom-hw-{g}-{e}-{st}"), l.into());
            }
            Self::Ram(iu, d) => {
                let g = if *iu { "inuse" } else { "idle" };
                let Some(v) = d else {
                    return (format!("darkbloom-hw-{g}-ram-auto"), "Auto".into());
                };
                return (
                    format!(
                        "darkbloom-hw-{g}-ram-{}",
                        if *v < 0 { "dec" } else { "inc" }
                    ),
                    format!("{v:+} GB"),
                );
            }
            Self::Reset => ("hw-reset-defaults", "Reset Defaults"),
            Self::DiscardDraft(ix) => DISCARD_META[(*ix as usize).min(2)],
            Self::SaveToDaemon(t, b) => (
                if *t == 0 {
                    "draft-save-daemon"
                } else {
                    "hw-save-daemon"
                },
                if *b { "Saving…" } else { "Save Settings" },
            ),
            Self::SaveLocalOnly => ("draft-save-local", "Save Locally"),
            _ => ("cmd", "Action"),
        };
        (format!("darkbloom-{id}"), lbl.into())
    }
}

fn act(cmd: DbCmd, style: ViewBtn, disabled: bool) -> ViewAction<DbCmd> {
    let (id, lbl) = cmd.id_label();
    ViewAction::new(id, lbl, style, disabled, cmd)
}
fn act_p(c: DbCmd, dis: bool) -> ViewAction<DbCmd> {
    act(c, ViewBtn::Primary, dis)
}
fn act_b(c: DbCmd, dis: bool) -> ViewAction<DbCmd> {
    act(c, ViewBtn::Ghost, dis)
}
fn act_g(c: DbCmd) -> ViewAction<DbCmd> {
    act(c, ViewBtn::Ghost, false)
}
fn act_s(c: DbCmd, on: bool, dis: bool) -> ViewAction<DbCmd> {
    act(c, ViewBtn::Segment(on), dis)
}
fn ca(c: DbCmd, st: ViewBtn, dis: bool) -> ViewControl<DbCmd> {
    ViewControl::Action(act(c, st, dis))
}
fn cp(c: DbCmd, dis: bool) -> ViewControl<DbCmd> {
    ViewControl::Action(act_p(c, dis))
}
fn cb(c: DbCmd, dis: bool) -> ViewControl<DbCmd> {
    ViewControl::Action(act_b(c, dis))
}
fn cs(c: DbCmd, on: bool, dis: bool) -> ViewControl<DbCmd> {
    ViewControl::Action(act_s(c, on, dis))
}
fn pill(label: &str, tone: ViewTone) -> ViewControl<DbCmd> {
    ViewControl::Pill {
        label: label.into(),
        tone,
    }
}
fn pnote(
    p: &mut ViewPage<DbCmd>,
    tone: ViewTone,
    title: impl Into<String>,
    body: impl Into<String>,
) {
    p.banner(None, tone, title, Some(body.into()), Vec::new());
}
fn kv_box(
    p: &mut ViewPage<DbCmd>,
    id: &str,
    t: impl Into<String>,
    d: impl Into<String>,
    v: impl Into<String>,
) {
    p.rows(id, |r| {
        r.kv(t, d, v);
    });
}
fn act_box(
    p: &mut ViewPage<DbCmd>,
    id: &str,
    t: impl Into<String>,
    d: impl Into<String>,
    a: ViewAction<DbCmd>,
) {
    p.rows(id, |r| {
        r.act(t, d, a);
    });
}
fn seg_row<T: Copy + PartialEq>(
    r: &mut ViewRows<DbCmd>,
    title: &str,
    sub: &str,
    prefix: &str,
    opts: &[(T, &str)],
    cur: T,
    dis: bool,
    cmd: impl Fn(T) -> DbCmd,
) {
    let acts = opts
        .iter()
        .enumerate()
        .map(|(ix, &(v, l))| ViewAction::active(format!("{prefix}-{ix}"), l, cur == v, dis, cmd(v)))
        .collect();
    r.acts(title, sub, acts);
}

pub fn pause_copy(locked: bool, offline: bool, local_only: bool) -> (&'static str, &'static str) {
    if locked {
        (
            "Session locked",
            "Unlock Cloak to inspect Darkbloom or change controls.",
        )
    } else if offline {
        (
            "Offline Session active",
            "Cloak cannot request earnings data during an Offline Session.",
        )
    } else if local_only {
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

pub fn apply_bool_switch(s: &mut DarkbloomUiSettings, code: u8) -> (&'static str, bool) {
    let (title, field) = match code {
        0 => ("Instant Handoff", &mut s.darkbloom_local_handoff),
        1 => ("Native Serving Schedule", &mut s.schedule_enabled),
        2 => ("Idle Model Unload", &mut s.idle_unload_enabled),
        3 => ("Automatic Darkbloom Updates", &mut s.auto_update),
        4 => ("Preload Model at Startup", &mut s.startup_preload),
        5 => ("Serve While In Use", &mut s.in_use_serve),
        6 => ("Auto-Pause on Battery", &mut s.pause_on_battery),
        7 => ("Auto-Pause When Running Hot", &mut s.pause_on_high_thermal),
        _ => ("Auto-Pause Quiet Hours", &mut s.quiet_hours_enabled),
    };
    *field = !*field;
    (title, *field)
}

pub struct DarkbloomViewInput<'a> {
    pub locked: bool,
    pub offline: bool,
    pub local_only: bool,
    pub net_ok: bool,
    pub links_ok: bool,
    pub is_normal: bool,
    pub is_dev_channel: bool,
    pub probe_busy: bool,
    pub control_busy: bool,
    pub is_live_connected: bool,
    pub has_unsaved: bool,
    pub dirty_fields: &'a [&'static str],
    pub sub_tab: u8,
    pub model_filter: u8,
    pub activity_filter: u8,
    pub insights_30d: bool,
    pub settings: &'a DarkbloomUiSettings,
    pub max_ram_cap_gb: u16,
    pub synced_rev: Option<&'a str>,
    pub conflict: Option<&'a str>,
    pub pending_sync: bool,
    pub pending_confirm: Option<&'a DarkbloomConfirm>,
    pub last_control_note: Option<&'a (bool, String, String)>,
    pub active_validate_id: Option<&'a str>,
    pub active_qos_pause: Option<&'a str>,
    pub active_operations: &'a [DarkbloomActiveOp],
    pub tel: &'a DarkbloomTelemetry,
    pub lease: &'a DarkbloomLease,
}

impl DarkbloomViewInput<'_> {
    fn refresh_blocked(&self) -> bool {
        self.locked || self.probe_busy || !self.is_normal
    }

    fn push_pause_banner(&self, p: &mut ViewPage<DbCmd>) {
        let (t, b) = pause_copy(self.locked, self.offline, self.local_only);
        let acts = (!self.locked)
            .then(|| act_p(DbCmd::Settings(0), false))
            .into_iter()
            .collect();
        p.banner(
            Some("darkbloom-privacy-pause"),
            ViewTone::SecurityOrange,
            t,
            Some(b.into()),
            acts,
        );
    }

    fn push_confirm_banner(&self, p: &mut ViewPage<DbCmd>) {
        let Some(confirm) = self.pending_confirm else {
            return;
        };
        let mut acts = Vec::new();
        let (id, tone, title, detail, ok) = match confirm {
            DarkbloomConfirm::EarnMode => (
                "darkbloom-serving-confirm",
                ViewTone::SecurityOrange,
                "Confirm Earn Mode".into(),
                "Enables/resumes Darkbloom Model Autopilot over 127.0.0.1 and saves Earn mode."
                    .into(),
                act_p(DbCmd::Confirm(0), self.locked || !self.net_ok),
            ),
            DarkbloomConfirm::SwitchModel { id, name } => (
                "darkbloom-switch-confirm",
                ViewTone::SecurityOrange,
                format!("Confirm Live Model Switch · {}", end_truncate(name, 48)),
                format!("Hot-swaps Darkbloom over 127.0.0.1 to {id} (dryRun: false)."),
                act_p(DbCmd::Confirm(1), self.locked || self.control_busy),
            ),
            DarkbloomConfirm::RemoveModel { id, name } => (
                "darkbloom-remove-confirm",
                ViewTone::SecurityOrange,
                format!("Confirm Model Removal · {}", end_truncate(name, 48)),
                format!("Deletes local Darkbloom model weights for {id} from disk."),
                act(
                    DbCmd::Confirm(3),
                    ViewBtn::Danger,
                    self.locked || self.control_busy,
                ),
            ),
            DarkbloomConfirm::InstallVerified => (
                "darkbloom-install-confirm",
                ViewTone::InfoBlue,
                "Confirm Verified Darkbloom Install".into(),
                concat!(
                    "Downloads latest Apple Silicon release from api.darkbloom.dev, verifies ",
                    "SHA-256 and Apple Developer ID Team SLDQ2GJ6TL, and stages into ~/.darkbloom.",
                )
                .into(),
                act_p(
                    DbCmd::Confirm(4),
                    self.locked || !self.net_ok || self.control_busy,
                ),
            ),
            DarkbloomConfirm::ExternalUrl(u) => {
                acts.push(act_g(DbCmd::Copy(0, (*u).into())));
                (
                    "darkbloom-external-confirm",
                    ViewTone::InfoBlue,
                    "Confirm External Link".into(),
                    end_truncate(u, 80),
                    act_p(DbCmd::Confirm(2), !self.links_ok),
                )
            }
            DarkbloomConfirm::DynamicExternalUrl(u) => {
                acts.push(act_g(DbCmd::Copy(0, u.clone())));
                (
                    "darkbloom-dyn-external-confirm",
                    ViewTone::InfoBlue,
                    "Confirm Verification Link".into(),
                    end_truncate(u, 80),
                    act_p(DbCmd::Confirm(5), !self.links_ok),
                )
            }
        };
        acts.push(ok);
        acts.push(act_g(DbCmd::Cancel));
        p.banner(Some(id), tone, title, Some(detail), acts);
    }

    fn push_draft_banner(&self, p: &mut ViewPage<DbCmd>) {
        if self.is_normal
            && let Some(conflict) = self.conflict
        {
            p.banner(
                Some("darkbloom-settings-conflict"),
                ViewTone::SecurityOrange,
                "Settings Revision Conflict",
                Some(conflict.into()),
                vec![
                    act_b(DbCmd::Refresh(5, false), self.locked || self.probe_busy),
                    act_p(DbCmd::DiscardDraft(2), self.locked || self.control_busy),
                ],
            );
            return;
        }
        if !self.has_unsaved {
            return;
        }
        let fields = self.dirty_fields.join(", ");
        let conn = self.is_normal && self.is_live_connected;
        let detail = if !self.is_normal {
            format!("Pending preview edits ({fields}) — saving disabled in BreakUI preview.")
        } else if self.locked {
            format!("Pending edits ({fields}) — unlock Cloak to save or discard.")
        } else if conn {
            match self.synced_rev {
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
        let mut acts = vec![act_b(
            DbCmd::DiscardDraft(0),
            self.locked || self.control_busy,
        )];
        if self.is_normal && !conn {
            acts.push(act_b(
                DbCmd::SaveLocalOnly,
                self.locked || self.control_busy,
            ));
        }
        acts.push(act_p(
            DbCmd::SaveToDaemon(0, self.control_busy),
            !(self.is_normal && !self.locked && !self.control_busy && !self.probe_busy && conn),
        ));
        p.banner(
            Some("darkbloom-unsaved-changes"),
            ViewTone::InfoBlue,
            "Unsaved changes",
            Some(detail),
            acts,
        );
    }

    fn push_active_ops(&self, p: &mut ViewPage<DbCmd>) {
        if !self.is_normal || self.active_operations.is_empty() {
            return;
        }
        let dis = self.locked || self.control_busy;
        p.rows("darkbloom-active-operations", |r| {
            for (ix, op) in self.active_operations.iter().enumerate() {
                let mut desc = Vec::new();
                desc.extend(op.model.clone());
                desc.extend(op.progress.map(|v| format!("{}%", pct(v))));
                desc.extend(op.user_code.as_ref().map(|c| format!("Code: {c}")));
                desc.extend(op.message.clone());
                let mut acts = Vec::new();
                if let Some(ref url) = op.verification_url {
                    acts.push(act_p(
                        DbCmd::OpenDynamicUrl(ix as u8 + 1, url.clone()),
                        !self.links_ok,
                    ));
                    acts.push(act_b(DbCmd::Copy(0, url.clone()), self.locked));
                }
                acts.push(act(
                    DbCmd::CancelOp(ix, op.id.clone()),
                    ViewBtn::Danger,
                    dis,
                ));
                r.acts(
                    format!("Active {} · {}", op.action, op.state),
                    if desc.is_empty() {
                        format!("Action {}", end_truncate(&op.id, 18))
                    } else {
                        desc.join(" · ")
                    },
                    acts,
                );
            }
        });
    }

    fn push_hw_strip(&self, p: &mut ViewPage<DbCmd>, hw: &Value) {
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
            (None, None) => if jb(obj(samp, "provider"), "running") {
                "Active"
            } else {
                "Idle"
            }
            .into(),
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
        let ane = jf(sa, "powerW")
            .map(|w| format!("ANE {w:.1} W"))
            .or_else(|| jf(sa, "active").map(|a| format!("ANE {}%", pct(a))))
            .unwrap_or_else(|| {
                if jb(obj(topo, "ane"), "present") {
                    "ANE idle"
                } else {
                    "No ANE"
                }
                .into()
            });
        let mem = obj(topo, "memory");
        let mut specs = Vec::new();
        specs.extend(js(topo, "model").map(|x| end_truncate(&x, 24)));
        specs.extend(
            ju(obj(topo, "gpu"), "cores")
                .filter(|c| *c > 0)
                .map(|c| format!("{c}-core GPU")),
        );
        specs.extend(
            jf(mem, "totalGb")
                .filter(|v| *v > 0.0)
                .map(|g| format!("{g:.0} GB unified")),
        );
        specs.extend(
            jf(mem, "peakBandwidthGbps")
                .filter(|v| *v > 0.0)
                .map(|r| format!("{r:.0} GB/s peak")),
        );
        specs.push(format!(
            "Thermal: {} · RAM: {} · Read-only Apple Silicon counters",
            text_or(obj(samp, "thermal"), "state", "unknown"),
            text_or(sm, "pressure", "unknown")
        ));
        let chip = end_truncate(&text_or(topo, "chip", "Apple Silicon"), 56);
        p.metrics(
            Some("darkbloom-hw-strip"),
            Some(&chip),
            Some(specs.join(" · ")),
            vec![
                ViewMetric::new(
                    "GPU",
                    jf(sg, "utilization").map_or("—".into(), |u| format!("{}%", pct(u))),
                    gs,
                ),
                ViewMetric::new(
                    "Power & Clock",
                    jf(sg, "powerW").map_or("—".into(), |w| format!("{w:.1} W")),
                    cs,
                ),
                ViewMetric::new(
                    "DRAM Bandwidth",
                    jf(sm, "bandwidthGbps").map_or("—".into(), |x| format!("{x:.1} GB/s")),
                    ms,
                ),
                ViewMetric::new(
                    "CPU & ANE",
                    cpu.map_or("—".into(), |c| format!("{}%", pct(c))),
                    format!("{} cores · {ane}", loads.len()),
                ),
            ],
        );
    }

    fn push_networks(&self, p: &mut ViewPage<DbCmd>, dk: &'static str) {
        p.sec(
            "darkbloom-networks-group",
            Some("Serving Networks"),
            Some("Read-only catalog.".into()),
            |r| {
                r.kv(
                    "Darkbloom · console.darkbloom.dev",
                    "Apple Silicon idle serving.",
                    dk,
                )
                .act(
                    "Antseed · USDC on Base · ANTS",
                    "Serve local inference with Colony across macOS, Windows, Linux.",
                    act_g(DbCmd::OpenAntseed),
                )
                .kv(
                    "Gonka · Network rewards (DePIN)",
                    "Shared AI compute network (early).",
                    "Researching",
                );
            },
        );
    }

    fn push_serve(&self, p: &mut ViewPage<DbCmd>) {
        let (st, cfg, dis) = (
            self.tel.status.as_ref(),
            self.settings,
            self.locked || self.control_busy,
        );
        let running = st.filter(|v| st_run(v));
        let graph = obj(st.unwrap_or(&Value::Null), "actionGraph");
        let mut detail = self.lease.detail.clone();
        let lt = map_lease_tone(self.lease.tone);
        let (tone, title, command) = match self.lease.kind {
            _ if self.locked => {
                detail = "Telemetry cleared while locked.".into();
                (
                    ViewTone::SecurityOrange,
                    "Unlock Cloak to inspect Darkbloom".into(),
                    None,
                )
            }
            LeaseKind::Stale => (
                ViewTone::ErrorRed,
                "Action guide · Re-check local Darkbloom service".into(),
                Some(DbCmd::Refresh(4, true)),
            ),
            LeaseKind::Paused => (
                lt,
                "Darkbloom is paused".into(),
                Some(DbCmd::Refresh(9, false)),
            ),
            LeaseKind::Starting => (
                lt,
                "Darkbloom is starting".into(),
                Some(DbCmd::Refresh(4, false)),
            ),
            LeaseKind::Running(e) => {
                if e {
                    detail = text_or(graph, "fundingNote", "No deposit required.");
                }
                (
                    lt,
                    if e {
                        "Darkbloom is earning on this Mac"
                    } else {
                        "Darkbloom is running"
                    }
                    .into(),
                    Some(DbCmd::Tab(4, 2)),
                )
            }
            LeaseKind::Idle => {
                if let Some(b) = arr(graph, "blockers").first() {
                    detail = js(b, "detail").unwrap_or(detail);
                    let vu = self
                        .active_operations
                        .iter()
                        .find_map(|o| o.verification_url.clone());
                    let a = match js(b, "code").as_deref() {
                        Some("policy_blocked") => DbCmd::Settings(4),
                        Some("no_fitting_model" | "needs_model") => DbCmd::Tab(4, 1),
                        Some("account_not_linked") => DbCmd::LinkAccount(0),
                        Some("dashboard_sign_in_needed") => DbCmd::AccountSignIn(0),
                        Some("linking_in_progress") if vu.is_some() => {
                            DbCmd::OpenDynamicUrl(0, vu.unwrap())
                        }
                        _ => DbCmd::Refresh(4, true),
                    };
                    (
                        ViewTone::InfoBlue,
                        format!(
                            "Next step · {}",
                            end_truncate(&text_or(b, "title", "Next step"), 48)
                        ),
                        Some(a),
                    )
                } else {
                    (
                        ViewTone::InfoBlue,
                        "Darkbloom connected and ready".into(),
                        Some(DbCmd::Tab(4, 1)),
                    )
                }
            }
            LeaseKind::Unavailable(0) => (
                ViewTone::InfoBlue,
                if self.probe_busy {
                    "Checking local Darkbloom control service…"
                } else {
                    "Next step · Check local Darkbloom service"
                }
                .into(),
                Some(DbCmd::Refresh(4, true)),
            ),
            LeaseKind::Unavailable(1) => (
                ViewTone::SecurityOrange,
                "Next step · Repair ~/.darkbloom/desktop/connection.json".into(),
                Some(DbCmd::Refresh(4, false)),
            ),
            LeaseKind::Unavailable(2) => (
                ViewTone::Neutral,
                "Next step · Start local Darkbloom control service".into(),
                Some(DbCmd::EnsureDaemon(0)),
            ),
            LeaseKind::Unavailable(_) => (
                ViewTone::Neutral,
                "Next step · Install verified Darkbloom runtime".into(),
                Some(DbCmd::InstallVerified(0)),
            ),
        };
        let cta: Vec<_> = command
            .into_iter()
            .map(|cmd| {
                let d = match &cmd {
                    DbCmd::Refresh(..) => self.refresh_blocked(),
                    DbCmd::InstallVerified(_) | DbCmd::LinkAccount(_) | DbCmd::AccountSignIn(_) => {
                        self.locked || !self.net_ok || self.control_busy
                    }
                    DbCmd::EnsureDaemon(_) => self.locked || self.control_busy,
                    DbCmd::OpenDynamicUrl(_, _) => !self.links_ok,
                    _ => false,
                };
                act_p(cmd, d)
            })
            .collect();
        p.banner(
            Some("darkbloom-action-guide"),
            tone,
            title,
            Some(detail),
            cta,
        );
        if let Some(reason) = self.active_qos_pause {
            pnote(p, ViewTone::SecurityOrange, "QoS Auto-Pause Active", reason);
        }
        self.push_active_ops(p);
        let mode_acts = DarkbloomServingMode::ALL
            .iter()
            .map(|&m| {
                act_s(
                    DbCmd::Mode(m),
                    cfg.serving_mode == m,
                    dis || (m == DarkbloomServingMode::Earn && !self.net_ok),
                )
            })
            .collect();
        let handoff_detail = if self.dirty_fields.contains(&"Instant Handoff") && self.is_normal {
            "Save under Unsaved changes at the top, then refresh Local Servers."
        } else {
            "Include Darkbloom's loopback endpoint in Local Servers (loopback alone does not verify downstream media routing)."
        };
        let serve_sub =
            "Controls Darkbloom serving state over 127.0.0.1 and local server discovery in Cloak.";
        p.sec(
            "darkbloom-serve-controls",
            Some("Serving Mode & Instant Handoff"),
            Some(serve_sub.into()),
            |r| {
                r.acts(
                    "Serving Mode",
                    "Off stops serving, Local pauses network earning, Earn enables/resumes Autopilot.",
                    mode_acts,
                )
                .sw(
                    "darkbloom-instant-handoff-switch",
                    "Instant Handoff",
                    handoff_detail,
                    cfg.darkbloom_local_handoff,
                    self.locked,
                    DbCmd::ToggleBool(0),
                )
                .act(
                    "Local Inference Servers",
                    "Check which servers are responding on this computer.",
                    act_g(DbCmd::LocalServers),
                );
                if self.is_normal && let Some((ok, h, d)) = self.last_control_note {
                    r.kv(h, d, if *ok { "Last action" } else { "Error" });
                }
            },
        );
        if let Some(hw) = self.tel.hardware.as_ref() {
            self.push_hw_strip(p, hw);
        }
        let (d_sum, ap_sub, ap_val) = if let Some(status) = running {
            let d = obj(status, "daemon");
            let pid = ju(d, "pid").map_or("PID ?".into(), |v| format!("PID {v}"));
            let acct = if jb(d, "linked") {
                js(d, "providerName")
                    .or_else(|| js(obj(d, "machine"), "name"))
                    .map_or("Linked".into(), |n| {
                        format!("Linked ({})", end_truncate(&n, 28))
                    })
            } else {
                "Not linked".into()
            };
            let svc = format!(
                "{} · v{} · {pid} · {acct}",
                text_or(d, "state", "stopped"),
                text_or(d, "version", "unknown")
            );
            let ap = obj(d, "autopilot");
            let (pool, mode) = if let Some(pair) = st_pair(status) {
                (format!("Cluster ({pair})"), "Cluster")
            } else if jb(ap, "enabled") {
                let (sel, pin) = pool_counts(ap);
                (
                    format!("{sel} in pool · {pin} pinned"),
                    if jb(ap, "paused") {
                        "Paused"
                    } else {
                        "Autopilot"
                    },
                )
            } else {
                ("Manual selection".into(), "Off")
            };
            (
                svc,
                format!(
                    "{} · {pool}",
                    end_truncate(
                        &active_model_names(arr(d, "activeModels"), "No active model"),
                        44
                    )
                ),
                mode,
            )
        } else {
            let inst = st.is_some_and(|v| jb(v, "installed"));
            (
                if inst {
                    "Installed locally, control daemon stopped"
                } else {
                    "Not connected to local Darkbloom service"
                }
                .into(),
                "Unavailable while daemon is offline.".into(),
                "Offline",
            )
        };
        let mv = match self.lease.kind {
            LeaseKind::Running(e) => {
                if e {
                    "Earning"
                } else {
                    "Running"
                }
            }
            LeaseKind::Starting | LeaseKind::Paused => self.lease.badge,
            LeaseKind::Idle => "Idle",
            LeaseKind::Unavailable(_) => "Offline",
            LeaseKind::Stale => "Stale",
        };
        let (lease_detail, lease_badge) = match self.lease.kind {
            LeaseKind::Unavailable(_) => (
                "No active lease · Unified memory is available for Cloak local models.".into(),
                "Available",
            ),
            _ => (self.lease.detail.clone(), self.lease.badge),
        };
        p.sec(
            "darkbloom-serve-monitor",
            Some("Live Monitor (Read-Only Telemetry)"),
            Some("Observed from MemoryGovernor and loopback 127.0.0.1.".into()),
            |r| {
                r.kv("MemoryGovernor Lease", lease_detail, lease_badge)
                    .kv("Darkbloom Service", d_sum, mv)
                    .kv("Active Model & Autopilot", ap_sub, ap_val)
                    .act(
                        "Schedule and unload preferences",
                        format!(
                            "Idle unload {} · Schedule {}",
                            cfg.unload_label(),
                            if cfg.schedule_enabled { "on" } else { "off" }
                        ),
                        act_g(DbCmd::Tab(1, 3)),
                    )
                    .acts(
                        "Quick Navigation",
                        "Jump to Models, Hardware, or Settings.",
                        [DbCmd::Tab(0, 1), DbCmd::Tab(0, 3), DbCmd::Settings(1)]
                            .into_iter()
                            .map(act_g)
                            .collect(),
                    );
            },
        );
        if running.is_none() {
            let (sb, status_note) = match self.lease.kind {
                LeaseKind::Stale => (
                    "Stale / Disconnected",
                    "Loopback status needs a fresh check.",
                ),
                LeaseKind::Unavailable(0) if self.probe_busy => {
                    ("Checking…", "Checking local Darkbloom service.")
                }
                LeaseKind::Unavailable(0) => (
                    "Not checked yet",
                    "Check whether Darkbloom is installed and running on this Mac.",
                ),
                LeaseKind::Unavailable(1) => (
                    "Connection rejected",
                    "Local connection file failed verification.",
                ),
                LeaseKind::Unavailable(2) => (
                    "Stopped",
                    "Darkbloom is installed, but the local control service is stopped.",
                ),
                _ => (
                    "Not installed",
                    "Darkbloom is not installed on this Mac. Use the install step above.",
                ),
            };
            let mut setup_actions = Vec::new();
            if matches!(self.lease.kind, LeaseKind::Unavailable(0)) {
                setup_actions.push(act_p(DbCmd::InstallVerified(1), dis || !self.net_ok));
            } else if matches!(
                self.lease.kind,
                LeaseKind::Unavailable(1) | LeaseKind::Stale
            ) {
                setup_actions.push(act_p(DbCmd::EnsureDaemon(1), dis));
            }
            setup_actions.push(act_b(DbCmd::Refresh(1, false), self.refresh_blocked()));
            setup_actions.push(act_b(DbCmd::Docs(false), !self.links_ok));
            p.sec(
                "darkbloom-setup-group",
                Some("Runtime & Verification"),
                None,
                |r| {
                    r.kv("Local Runtime Status", status_note, sb).acts(
                        "Signature Verification & Diagnostics",
                        "Cloak verifies the signed release and SHA-256 digest before installing. \
                     Inspect signing details in Hardware or before confirming install.",
                        setup_actions,
                    );
                },
            );
        }
        self.push_networks(
            p,
            if running.is_some() {
                "Connected"
            } else {
                "Available"
            },
        );
    }

    fn push_models(&self, p: &mut ViewPage<DbCmd>) {
        let (st, dis) = (self.tel.status.as_ref(), self.locked || self.control_busy);
        let ap_row = if let Some(s) = st.filter(|v| st_run(v)) {
            if let Some(pair) = st_pair(s) {
                ViewRow::kv(
                    "Model Autopilot Controls",
                    format!("Paused in cluster mode ({pair})."),
                    "Cluster active",
                )
            } else {
                let d = obj(s, "daemon");
                let ap = obj(d, "autopilot");
                if jb(ap, "enabled") {
                    let paused = jb(ap, "paused");
                    let (sel, pin) = pool_counts(ap);
                    let sub = format!(
                        "{} in pool · {pin} pinned · {}{}",
                        plural(sel, "model", "models"),
                        if paused {
                            "Paused".into()
                        } else {
                            text_or(ap, "phase", "Active")
                        },
                        if self.net_ok {
                            ""
                        } else {
                            " · Resume/Sync blocked"
                        }
                    );
                    let op = if paused { ApOp::Resume } else { ApOp::Pause };
                    ViewRow::actions(
                        "Model Autopilot Controls",
                        sub,
                        vec![
                            act_s(DbCmd::Ap(op), paused, dis || (paused && !self.net_ok)),
                            act_b(DbCmd::Ap(ApOp::Sync), dis || !self.net_ok),
                            act(DbCmd::Ap(ApOp::Disable), ViewBtn::Danger, dis),
                        ],
                    )
                } else if !self.net_ok {
                    ViewRow::action(
                        "Model Autopilot Controls",
                        "Cloak needs Cloud allowed with Offline Session off to sync Autopilot.",
                        act_b(DbCmd::Settings(2), self.locked),
                    )
                } else if !jb(d, "linked") {
                    ViewRow::action(
                        "Model Autopilot Controls",
                        "Link your Darkbloom provider account directly from Cloak before enrolling Autopilot.",
                        act_p(DbCmd::LinkAccount(1), dis || !self.net_ok),
                    )
                } else if ju(obj(s, "actionGraph"), "eligibleModelCount").unwrap_or(0) == 0 {
                    ViewRow::action(
                        "Model Autopilot Controls",
                        "Darkbloom reports no eligible model within its memory budget.",
                        act_b(DbCmd::Refresh(7, false), self.refresh_blocked()),
                    )
                } else {
                    ViewRow::action(
                        "Model Autopilot Controls",
                        "Enroll eligible models into Model Autopilot with local endpoint handoff enabled.",
                        act_p(DbCmd::EnableAutopilot, dis || !self.net_ok),
                    )
                }
            }
        } else {
            ViewRow::kv(
                "Model Autopilot Controls",
                "Connect Darkbloom to manage Autopilot.",
                "Offline",
            )
        };
        p.sec(
            "darkbloom-models-autopilot",
            Some("Controls · Model Autopilot"),
            Some("Enroll, Resume, and Sync Pool require Cloud allowed.".into()),
            |r| {
                r.push(ap_row);
            },
        );
        self.push_active_ops(p);
        if self.is_normal
            && let Some((ok, t, d)) = self.last_control_note
        {
            pnote(
                p,
                if *ok {
                    ViewTone::InfoBlue
                } else {
                    ViewTone::ErrorRed
                },
                t,
                d.clone(),
            );
        }
        let cap = self
            .tel
            .pin_budget_gb
            .or_else(|| st.and_then(st_pin))
            .map_or("RAM fit reported by Darkbloom".into(), |g| {
                format!("Pin budget: {g:.0} GB")
            });
        p.tabs(
            "darkbloom-model-filter",
            [(0, "Recommended"), (1, "All Network"), (2, "On This Mac")]
                .into_iter()
                .map(|(v, l)| (l.into(), self.model_filter == v, DbCmd::ModelFilter(v)))
                .collect(),
        )
        .quiet(format!(
            "{cap} · {}",
            if self.net_ok {
                "Per-chip earnings on"
            } else {
                "Local fit only"
            }
        ));
        if !st.is_some_and(st_run) {
            act_box(
                p,
                "darkbloom-models-offline",
                "Model Catalog Unavailable (Offline)",
                "Start Darkbloom or open Local → Models.",
                act_g(DbCmd::LocalModels(1)),
            );
            return;
        }
        if self.is_normal
            && let Some(err) = &self.tel.models_error
        {
            pnote(
                p,
                ViewTone::SecurityOrange,
                "Model catalog error",
                err.clone(),
            );
            return;
        }
        let mut flt: Vec<&DarkbloomModelEntry> = self
            .tel
            .models
            .iter()
            .filter(|m| match self.model_filter {
                1 => m.network,
                2 => m.downloaded,
                _ => m.eligible && m.network,
            })
            .collect();
        flt.sort_by_cached_key(|m| {
            (
                std::cmp::Reverse((
                    m.serving,
                    m.eligible,
                    m.chip_median_micro_usd_day.unwrap_or(0),
                )),
                m.display_name.to_ascii_lowercase(),
            )
        });
        if flt.is_empty() {
            let msg = st
                .and_then(|v| {
                    arr(obj(v, "actionGraph"), "blockers")
                        .iter()
                        .find(|b| js(b, "code").as_deref() == Some("catalog_unavailable"))
                        .and_then(|b| js(b, "detail"))
                        .map(|d| {
                            format!("Model catalog unavailable: {}", redact_diagnostic_text(&d))
                        })
                })
                .unwrap_or_else(|| {
                    match self.model_filter {
                        2 => "Download a model in Darkbloom, then refresh here.",
                        1 => "No network models reported by daemon.",
                        _ => "Darkbloom reports no eligible model within its memory budget.",
                    }
                    .into()
                });
            act_box(
                p,
                "darkbloom-models-empty",
                "No Models In Filter",
                msg,
                act_b(DbCmd::Refresh(8, false), self.refresh_blocked()),
            );
            return;
        }
        let ap_on = st.is_some_and(|v| {
            jb(obj(obj(v, "daemon"), "autopilot"), "enabled") && st_pair(v).is_none()
        });
        p.rows("darkbloom-models-list", |r| {
            for (ix, m) in flt.iter().enumerate() {
                let mut ctrls = Vec::new();
                if ap_on && (m.pinned || m.downloaded || (self.net_ok && m.in_autopilot_pool)) {
                    ctrls.push(cb(
                        DbCmd::Pin(ix, m.id.clone(), m.pinned),
                        dis || (!m.pinned && !m.downloaded && !self.net_ok),
                    ));
                }
                if m.serving {
                    ctrls.push(pill("Serving", ViewTone::LiveGreen));
                } else if m.downloaded {
                    let vb = self.control_busy && self.active_validate_id == Some(m.id.as_str());
                    ctrls.push(cb(DbCmd::Validate(ix, m.id.clone(), vb), dis));
                    ctrls.push(ca(
                        DbCmd::RemoveModel(ix, m.id.clone(), m.display_name.clone()),
                        ViewBtn::Danger,
                        dis,
                    ));
                    ctrls.push(cs(
                        DbCmd::Switch(ix, m.id.clone(), m.display_name.clone()),
                        m.eligible,
                        dis || !m.eligible,
                    ));
                } else if m.eligible {
                    ctrls.push(cp(
                        DbCmd::DownloadModel(ix, m.id.clone()),
                        dis || !self.net_ok,
                    ));
                } else {
                    ctrls.push(ViewControl::Quiet("Too large".into()));
                }
                r.ctrls(
                    end_truncate(&m.display_name, 52),
                    end_truncate(&m.sub(self.net_ok, true), 92),
                    ctrls,
                );
            }
        });
    }

    fn push_live_monitor(&self, p: &mut ViewPage<DbCmd>, st: &Value) {
        let d = obj(st, "daemon");
        let (act_v, met) = (obj(d, "activity"), obj(d, "metrics"));
        let am = arr(act_v, "models");
        let sm = |k: &str| {
            (!am.is_empty()).then(|| {
                am.iter()
                    .filter_map(|x| ju(x, k))
                    .fold(0u64, u64::saturating_add)
            })
        };
        let (ds, ps) = (
            text_or(d, "state", "stopped"),
            text_or(d, "providerStatus", "local"),
        );
        p.sec(
            "darkbloom-live-monitor",
            Some("Live Session Monitor"),
            None,
            |r| {
                r.kv(
                    "Daemon Health",
                    format!("State: {ds} · Provider: {ps}"),
                    if ds == "running" { "Healthy" } else { &ds },
                );
                if let Some(v) = jf(met, "tokensPerSecond").or_else(|| jf(met, "tps")) {
                    r.kv(
                        "Throughput",
                        "Observed inference rate",
                        format!("{v:.1} tok/s"),
                    );
                }
                if let Some(sv) = vu(met, &["requestsServed", "totalRequests"])
                    .or_else(|| vu(act_v, &["requests", "countedRequests"]))
                {
                    let ac = sm("running")
                        .or_else(|| vu(met, &["activeRequests", "inFlight"]))
                        .unwrap_or(0);
                    r.kv(
                        "Session Requests",
                        format!("{ac} active · {} waiting", sm("waiting").unwrap_or(0)),
                        sv.to_string(),
                    );
                }
                if let Some(tok) = vu(
                    act_v,
                    &["processedOutputTokens", "processedTokens", "tokens"],
                ) {
                    r.kv(
                        "Session Output Tokens",
                        format!(
                            "Cached: {}",
                            fmt_tok(ju(act_v, "cachedInputTokens").unwrap_or(0))
                        ),
                        fmt_tok(tok),
                    );
                }
                if let Some(a) = ju(act_v, "earningsMicroUsd").filter(|a| *a > 0) {
                    r.kv(
                        "Session Settled",
                        "Settled this session",
                        format_usd_micros(a),
                    );
                }
                if let Some(u) = jf(met, "uptimeSeconds").filter(|u| *u >= 1.0 && *u < 1e11) {
                    let m: u64 = format!("{:.0}", (u / 60.0).floor()).parse().unwrap_or(0);
                    r.kv(
                        "Session Uptime",
                        "Active daemon uptime",
                        if m >= 60 {
                            format!("{}h {}m", m / 60, m % 60)
                        } else {
                            format!("{m}m")
                        },
                    );
                }
            },
        );
    }

    fn push_activity(&self, p: &mut ViewPage<DbCmd>) {
        let running = self.tel.status.as_ref().filter(|v| st_run(v));
        if self.locked || !self.net_ok {
            act_box(
                p,
                "darkbloom-activity-blocked",
                "Earnings data unavailable in Cloak",
                pause_copy(self.locked, self.offline, self.local_only).1,
                act_p(DbCmd::Settings(3), self.locked),
            );
            if let Some(st) = running {
                self.push_live_monitor(p, st);
            }
            return;
        }
        let Some(st) = running else {
            act_box(
                p,
                "darkbloom-activity-offline",
                "Activity Unavailable (Offline)",
                "Connect local Darkbloom to inspect earnings.",
                act_b(DbCmd::Refresh(2, false), self.refresh_blocked()),
            );
            return;
        };
        p.header(
            "Live Monitor · Settled Earnings & Insights",
            Some("Read-only cloak_darkbloom_earnings (0% cut).".into()),
            vec![
                ViewControl::Action(ViewAction::active(
                    "darkbloom-insights-win-0",
                    "7d",
                    !self.insights_30d,
                    false,
                    DbCmd::InsightsWin(false),
                )),
                ViewControl::Action(ViewAction::active(
                    "darkbloom-insights-win-1",
                    "30d",
                    self.insights_30d,
                    false,
                    DbCmd::InsightsWin(true),
                )),
                ViewControl::Action(act_g(DbCmd::Console)),
            ],
        );
        if !jb(obj(st, "daemon"), "linked") {
            kv_box(
                p,
                "darkbloom-activity-unlinked",
                "Account Not Linked",
                "Link a free Darkbloom account to view 7d/30d earnings.",
                "Not linked",
            );
        } else if self.is_normal
            && let Some(err) = &self.tel.earnings_error
        {
            pnote(
                p,
                ViewTone::SecurityOrange,
                "Cloud earnings unavailable",
                err.clone(),
            );
        } else if let Some(earn) = self.tel.earnings.as_ref() {
            let cloud = obj(earn, "cloud");
            let cerr = js(cloud, "error").map(|s| redact_diagnostic_text(&s));
            if !jb(cloud, "linked") {
                pnote(
                    p,
                    ViewTone::SecurityOrange,
                    "Darkbloom session required",
                    cerr.unwrap_or_else(|| "Sign in to Darkbloom to sync settled earnings.".into()),
                );
            } else {
                if let Some(c) = cerr {
                    pnote(p, ViewTone::SecurityOrange, "Darkbloom session note", c);
                }
                let win = js(earn, "window")
                    .unwrap_or_else(|| if self.insights_30d { "30d" } else { "7d" }.into());
                let ins = earn.get("insights").filter(|x| x.is_object());
                let (tot, jobs, pr, cp_t, days) = ins.map(summarize_insights).unwrap_or_default();
                let usd = |k: &str| ju(cloud, k).map_or("—".into(), format_usd_micros);
                let st_n = ju(cloud, "settledRecords")
                    .map_or("Settled".into(), |n| plural(n as usize, "job", "jobs"));
                p.metrics(
                    None,
                    None,
                    None,
                    vec![
                        ViewMetric::new("Payout Balance", usd("balanceMicroUsd"), "Auto-accrued"),
                        ViewMetric::new("Last 7 Days", usd("weekMicroUsd"), "Cloud 7d"),
                        ViewMetric::new("Lifetime", usd("lifetimeMicroUsd"), st_n),
                        ViewMetric::new(
                            "This Mac (24h)",
                            usd("localDayMicroUsd"),
                            if ins.is_some() {
                                format!("{} out tok", fmt_tok(cp_t))
                            } else {
                                "Local 24h".into()
                            },
                        ),
                    ],
                );
                if ins.is_some() {
                    let max_d = if win == "30d" { 14 } else { 7 };
                    p.rows("darkbloom-insights-rows", |r| {
                        r.kv(
                            format!("{win} Insights Totals"),
                            format!(
                                "{} · {} in · {} out",
                                plural(jobs as usize, "job", "jobs"),
                                fmt_tok(pr),
                                fmt_tok(cp_t)
                            ),
                            format_usd_micros(tot),
                        );
                        for d in days.iter().take(max_d) {
                            r.kv(
                                vs(d, &["id", "date"]).unwrap_or_else(|| "day".into()),
                                format!(
                                    "{} · {} out",
                                    plural(ju(d, "jobs").unwrap_or(0) as usize, "job", "jobs"),
                                    fmt_tok(ju(d, "completionTokens").unwrap_or(0))
                                ),
                                format_usd_micros(ins_micros(d)),
                            );
                        }
                        if days.len() > max_d {
                            r.kv(
                                "Earlier Days",
                                format!(
                                    "All {} included in {win} totals.",
                                    plural(days.len(), "day", "days")
                                ),
                                format!("+{}d", days.len() - max_d),
                            );
                        }
                    });
                } else {
                    kv_box(
                        p,
                        "darkbloom-insights-unavailable",
                        format!("{win} Insights"),
                        "Not returned by daemon.",
                        "Unavailable",
                    );
                }
                let mach = arr(cloud, "machines");
                if !mach.is_empty() {
                    let hdr = format!("My Darkbloom Fleet ({})", mach.len());
                    p.sec("darkbloom-fleet-rows", Some(&hdr), None, |r| {
                        for m in mach.iter().take(10) {
                            let val = ju(m, "dayMicroUsd")
                                .map(|v| format!("{}/24h", format_usd_micros(v)))
                                .or_else(|| {
                                    ju(m, "lifetimeMicroUsd")
                                        .map(|v| format!("{} life", format_usd_micros(v)))
                                })
                                .unwrap_or_else(|| {
                                    vu(m, &["requests24h", "requests_24h"])
                                        .map_or("—".into(), |x| format!("{x} reqs"))
                                });
                            r.kv(
                                end_truncate(&text_or(m, "name", "Unnamed Mac"), 40),
                                format!(
                                    "{} · {} · {}",
                                    text_or(m, "chip", "Apple Silicon"),
                                    plural(arr(m, "models").len(), "model", "models"),
                                    text_or(m, "status", "unknown")
                                ),
                                val,
                            );
                        }
                    });
                }
                if let Some(hist) = earn.get("requestHistory").filter(|h| h.is_object()) {
                    p.rows("darkbloom-req-history", |r| {
                        seg_row(
                            r,
                            "Recent Local Requests",
                            "Metadata only — prompts never stored.",
                            "darkbloom-req-filter",
                            &[(0, "All"), (1, "Settled"), (2, "Completed"), (3, "Failed")],
                            self.activity_filter,
                            false,
                            DbCmd::ActivityFilter,
                        );
                        let mut count = 0usize;
                        for (rec, o) in arr(hist, "records")
                            .iter()
                            .take(40)
                            .filter_map(|rec| {
                                let o = text_or(rec, "outcome", "unknown");
                                let ok = match self.activity_filter {
                                    1 => o.eq_ignore_ascii_case("settled"),
                                    2 => o.eq_ignore_ascii_case("completed"),
                                    3 => {
                                        o.eq_ignore_ascii_case("failed")
                                            || o.eq_ignore_ascii_case("cancelled")
                                    }
                                    _ => true,
                                };
                                ok.then_some((rec, o))
                            })
                            .take(15)
                        {
                            count += 1;
                            let dur = ju(rec, "durationMs")
                                .map_or(String::new(), |ms| format!(" · {ms} ms"));
                            r.kv(
                                end_truncate(&text_or(rec, "model", "Unknown"), 42),
                                format!(
                                    "{} in · {} out{dur} · {o}",
                                    ju(rec, "inputTokens").unwrap_or(0),
                                    ju(rec, "outputTokens").unwrap_or(0)
                                ),
                                ju(rec, "earningsMicroUsd").map_or(o, format_usd_micros),
                            );
                        }
                        if count == 0 {
                            r.kv(
                                "No matching requests",
                                "No local requests match this filter.",
                                "0",
                            );
                        }
                    });
                } else {
                    kv_box(
                        p,
                        "darkbloom-req-unavailable",
                        "Recent Local Requests",
                        "Local request history was not returned by Darkbloom.",
                        "Unavailable",
                    );
                }
            }
        } else {
            kv_box(
                p,
                "darkbloom-earnings-pending",
                "Earnings Not Loaded",
                "Click Refresh Local Service to load insights.",
                "Pending",
            );
        }
        self.push_live_monitor(p, st);
    }

    fn push_hardware(&self, p: &mut ViewPage<DbCmd>) {
        let (st, cfg, lk, cap) = (
            self.tel.status.as_ref(),
            self.settings,
            self.locked,
            self.max_ram_cap_gb,
        );
        if let Some(hw) = self.tel.hardware.as_ref() {
            self.push_hw_strip(p, hw);
            p.sec(
                "darkbloom-cooling-group",
                Some("Live Monitor · Cooling & Thermal Telemetry"),
                None,
                |r| {
                    if let Some(c) = self.tel.cooling.as_ref() {
                        let temp = jf(c, "temperature")
                            .or_else(|| jf(c, "tempC"))
                            .filter(|t| *t > 0.0 && *t < 150.0)
                            .map_or("—".into(), |t| format!("{t:.1}°C"));
                        let mode = if jb(c, "enabled") {
                            "Custom".into()
                        } else {
                            text_or(c, "mode", "auto")
                        };
                        r.kv(
                            "Thermal & Fan Telemetry",
                            format!(
                                "Supported: {} · Thermal: {}",
                                if jb(c, "supported") { "Yes" } else { "No" },
                                text_or(obj(obj(hw, "sample"), "thermal"), "state", "unknown")
                            ),
                            format!("{temp} · {mode}"),
                        );
                        for (ix, fan) in arr(c, "fans").iter().take(8).enumerate() {
                            let rv = jf(fan, "rpm").unwrap_or(0.0).clamp(0.0, 50_000.0);
                            let mv = jf(fan, "maxRpm")
                                .filter(|m| *m > 0.0)
                                .map(|m| m.min(50_000.0));
                            let pc = mv.map_or(0, |m| pct((rv / m).clamp(0.0, 1.0)));
                            let rpm = mv.map_or_else(
                                || format!("{rv:.0} RPM"),
                                |m| format!("{rv:.0} / {m:.0} RPM"),
                            );
                            r.meter(
                                format!("darkbloom-fan-{ix}"),
                                end_truncate(&text_or(fan, "name", "Fan"), 32),
                                pc,
                                rpm,
                                ViewTone::InfoBlue,
                            );
                        }
                        if let Some(err) = js(c, "error") {
                            r.kv("Cooling Note", redact_diagnostic_text(&err), "Notice");
                        }
                    } else {
                        r.kv(
                            "Cooling & Fans",
                            "Fan telemetry not reported.",
                            "Unavailable",
                        );
                    }
                },
            );
        } else {
            let d = if st.is_some_and(st_run) {
                self.is_normal
                    .then(|| self.tel.hardware_error.clone())
                    .flatten()
                    .unwrap_or_else(|| "No hardware counters returned.".into())
            } else {
                "GPU, power, DRAM, and fan counters come from loopback API.".into()
            };
            act_box(
                p,
                "darkbloom-hw-offline",
                "Apple Silicon Telemetry Unavailable",
                d,
                act_b(DbCmd::Refresh(3, false), self.refresh_blocked()),
            );
        }
        let hours_row =
            |r: &mut ViewRows<DbCmd>, q: bool, t: &str, sub: String, (s_h, e_h): (u8, u8)| {
                r.ctrls(
                    t,
                    sub,
                    vec![
                        cb(DbCmd::Hour(q, true, 23), lk),
                        ViewControl::Quiet(fmt_h(s_h)),
                        cb(DbCmd::Hour(q, true, 1), lk),
                        ViewControl::Quiet("to".into()),
                        cb(DbCmd::Hour(q, false, 23), lk),
                        ViewControl::Quiet(fmt_h(e_h)),
                        cb(DbCmd::Hour(q, false, 1), lk),
                    ],
                );
            };
        let ram_ctrls = |iu: bool, step: i16, (cur, cap_gb): (u16, u16), lbl: String| {
            let manual = iu || cur > 0;
            let mut v = vec![
                cb(DbCmd::Ram(iu, Some(-step)), lk || (manual && cur <= 4)),
                ViewControl::Quiet(lbl),
                cb(DbCmd::Ram(iu, Some(step)), lk || (manual && cur >= cap_gb)),
            ];
            if !iu {
                v.push(cs(DbCmd::Ram(false, None), cur == 0, lk));
            }
            v
        };
        let conn = self.is_normal && self.is_live_connected;
        p.sec(
            "darkbloom-hw-schedule-group",
            Some("Controls · Darkbloom Schedule & Settings"),
            Some("Revision-checked daemon sync (provider.toml) + local 0600 merge.".into()),
            |r| {
                r.sw(
                    "darkbloom-hw-schedule-toggle",
                    "Native Serving Schedule",
                    "Restrict serving by weekday and hour window.",
                    cfg.schedule_enabled,
                    lk,
                    DbCmd::ToggleBool(1),
                );
                if cfg.schedule_enabled {
                    let days = DAYS
                        .iter()
                        .map(|&d| {
                            let on = cfg.schedule_days.iter().any(|x| x == d);
                            act_s(
                                DbCmd::Day(d),
                                on,
                                lk || (on && cfg.schedule_days.len() <= 1),
                            )
                        })
                        .collect();
                    let (sh, eh) = (cfg.schedule_start_hour, cfg.schedule_end_hour);
                    r.acts(
                        "Schedule Days",
                        "Editing the schedule replaces all windows with one whole-hour window.",
                        days,
                    );
                    hours_row(
                        r,
                        false,
                        "Serving Window",
                        format!(
                            "{} to {} ({})",
                            fmt_h(sh),
                            fmt_h(eh),
                            cfg.schedule_days.join(", ")
                        ),
                        (sh, eh),
                    );
                }
                r.sw(
                    "darkbloom-hw-idle-unload-toggle",
                    "Idle Model Unload",
                    format!("Auto-unload idle models ({}).", cfg.unload_label()),
                    cfg.idle_unload_enabled,
                    lk,
                    DbCmd::ToggleBool(2),
                );
                if cfg.idle_unload_enabled {
                    seg_row(
                        r,
                        "Idle Unload Timeout",
                        "Inactivity before unloading.",
                        "darkbloom-hw-unload",
                        &[
                            (15, "15 min"),
                            (30, "30 min"),
                            (60, "60 min"),
                            (120, "2 hr"),
                        ],
                        cfg.idle_unload_minutes,
                        lk,
                        DbCmd::SetUnloadMins,
                    );
                }
                r.sw(
                    "darkbloom-hw-auto-update-toggle",
                    "Automatic Darkbloom Updates",
                    "Keep Apple-signed runtime updated when Cloud allowed.",
                    cfg.auto_update,
                    lk,
                    DbCmd::ToggleBool(3),
                )
                .sw(
                    "darkbloom-hw-startup-preload-toggle",
                    "Preload Model at Startup",
                    "Warm selected model into memory at startup.",
                    cfg.startup_preload,
                    lk,
                    DbCmd::ToggleBool(4),
                );
                let sync_sub = if self.is_normal && self.conflict.is_some() {
                    "Daemon settings changed outside Cloak — reload daemon settings before saving."
                        .into()
                } else if !self.is_normal {
                    "BreakUI preview mode — saving disabled.".into()
                } else if !conn {
                    "Connect to your local Darkbloom daemon on 127.0.0.1 to sync provider.toml."
                        .into()
                } else if self.has_unsaved {
                    let fs = self.dirty_fields.join(", ");
                    match self.synced_rev {
                        Some(rev) => format!(
                            "Unsaved edits ({fs}) · Daemon rev {}.",
                            end_truncate(rev, 20)
                        ),
                        None => {
                            format!("Unsaved edits ({fs}) · Daemon reports no settings revision.")
                        }
                    }
                } else if self.pending_sync {
                    "Select Refresh Local Service to check for the new Darkbloom settings revision."
                        .into()
                } else {
                    match self.synced_rev {
                        Some(rev) => format!(
                            "Supported settings synced with Darkbloom (rev {}).",
                            end_truncate(rev, 24)
                        ),
                        None => {
                            "Connected to loopback daemon; local Cloak settings are up to date."
                                .into()
                        }
                    }
                };
                let mut s_ctrls = Vec::new();
                if self.is_normal && self.conflict.is_some() {
                    s_ctrls.push(pill("Conflict", ViewTone::SecurityOrange));
                } else if self.has_unsaved {
                    s_ctrls.push(pill("Unsaved changes", ViewTone::SecurityOrange));
                    s_ctrls.push(cb(DbCmd::DiscardDraft(1), lk || self.control_busy));
                } else if conn && self.pending_sync {
                    s_ctrls.push(pill("Waiting for revision", ViewTone::InfoBlue));
                } else if conn && self.synced_rev.is_some() {
                    s_ctrls.push(pill("Synced", ViewTone::LiveGreen));
                }
                s_ctrls.push(cp(
                    DbCmd::SaveToDaemon(1, self.control_busy),
                    !(self.is_normal
                        && !lk
                        && !self.control_busy
                        && !self.probe_busy
                        && conn
                        && self.conflict.is_none()
                        && self.has_unsaved),
                ));
                r.ctrls(
                    "Save supported settings and local preferences",
                    sync_sub,
                    s_ctrls,
                );
            },
        );
        let shown_i = cfg.idle_max_ram_gb.min(cap);
        let eff_i = if cfg.idle_max_ram_gb == 0 {
            cap
        } else {
            shown_i
        };
        let i_lbl = if cfg.idle_max_ram_gb == 0 {
            format!("Auto ({cap} GB)")
        } else {
            format!("{shown_i} / {cap} GB")
        };
        let act_r = st
            .and_then(|v| jf(obj(obj(v, "daemon"), "memory"), "activeGb"))
            .map_or("0.0 GB".into(), |a| format!("{a:.1} GB"));
        let qos_sub = concat!(
            "Cloak enforces Battery, Thermal, Quiet Hours, and Foreground Preemption ",
            "pauses by sending pause/stop to Darkbloom; RAM and compute caps stay Cloak ",
            "planning limits.",
        );
        p.sec(
            "darkbloom-limits-qos",
            Some("Resource Limits & Active QoS Pauses"),
            Some(qos_sub.into()),
            |r| {
                r.ctrls(
                    "Idle Max RAM Cap",
                    format!(
                        "Active memory {act_r} · {} · Local preference only.",
                        self.lease.badge
                    ),
                    ram_ctrls(false, 4, (shown_i, cap), i_lbl),
                );
                seg_row(
                    r,
                    "Idle Compute Cap",
                    "Preferred GPU use while idle.",
                    "darkbloom-hw-idle-compute",
                    &[(25, "25%"), (50, "50%"), (75, "75%"), (100, "100%")],
                    cfg.idle_compute_pct,
                    lk,
                    DbCmd::SetIdleCompute,
                );
                seg_row(
                    r,
                    "Idle After",
                    "Preferred idle delay.",
                    "darkbloom-hw-idle-after",
                    &[(2, "2m"), (5, "5m"), (10, "10m"), (15, "15m"), (30, "30m")],
                    cfg.idle_after_minutes,
                    lk,
                    DbCmd::SetIdleAfter,
                );
                r.sw(
                    "darkbloom-hw-in-use-toggle",
                    "Serve While In Use",
                    "Planning preference for when you use this Mac.",
                    cfg.in_use_serve,
                    lk,
                    DbCmd::ToggleBool(5),
                );
                if cfg.in_use_serve {
                    let shown_u = cfg.in_use_max_ram_gb.min(eff_i);
                    r.ctrls(
                        "In-Use Max RAM Cap",
                        format!("Clamped to {eff_i} GB idle cap."),
                        ram_ctrls(true, 2, (shown_u, eff_i), format!("{shown_u} / {eff_i} GB")),
                    );
                }
                r.sw(
                    "darkbloom-hw-pause-battery",
                    "Auto-Pause on Battery",
                    "Pauses Darkbloom automatically on battery power or Low Power Mode.",
                    cfg.pause_on_battery,
                    lk,
                    DbCmd::ToggleBool(6),
                )
                .sw(
                    "darkbloom-hw-pause-thermal",
                    "Auto-Pause When Running Hot",
                    "Pauses Darkbloom automatically when macOS thermal state reaches serious/critical.",
                    cfg.pause_on_high_thermal,
                    lk,
                    DbCmd::ToggleBool(7),
                )
                .sw(
                    "darkbloom-hw-quiet-hours",
                    "Auto-Pause Quiet Hours",
                    format!(
                        "Automatically pauses Darkbloom from {} to {}.",
                        fmt_h(cfg.quiet_start_hour),
                        fmt_h(cfg.quiet_end_hour)
                    ),
                    cfg.quiet_hours_enabled,
                    lk,
                    DbCmd::ToggleBool(8),
                );
                if cfg.quiet_hours_enabled {
                    hours_row(
                        r,
                        true,
                        "Quiet Hours Window",
                        "Cloak automatically pauses Darkbloom during these hours.".into(),
                        (cfg.quiet_start_hour, cfg.quiet_end_hour),
                    );
                }
                if *cfg != DarkbloomUiSettings::default() {
                    r.act(
                        "Reset Darkbloom Controls & Limits",
                        "Restores default mode, RAM caps, and schedule.",
                        act_b(DbCmd::Reset, lk),
                    );
                }
            },
        );
        p.sec(
            "darkbloom-local-api",
            Some("Local Loopback API & Token Boundary"),
            Some("Raw bearer tokens are never read into UI state.".into()),
            |r| {
                match st
                    .and_then(|v| js(obj(v, "daemon"), "endpointBaseUrl"))
                    .and_then(|u| sanitize_loopback_endpoint(&u))
                {
                    Some(u) => r.act(
                        "Local Loopback OpenAI Endpoint",
                        format!("{} · Loopback-only (127.0.0.1)", middle_truncate(&u, 48)),
                        act_b(DbCmd::Copy(2, u), lk),
                    ),
                    None => r.kv(
                        "Local Loopback OpenAI Endpoint",
                        "Appears once local daemon connects.",
                        "Not connected",
                    ),
                }
                .kv(
                    "Runtime Signature",
                    "Verified before staging into ~/.darkbloom.",
                    "Apple Developer ID Team SLDQ2GJ6TL · SHA-256",
                )
                .kv(
                    "Control Auth Token",
                    "Owner-only connection.json (symlinks rejected, process ID checked).",
                    "Redacted",
                )
                .kv(
                    "Terminal Diagnostics",
                    "`darkbloom status` · `darkbloom doctor` · `darkbloom fan status`",
                    "Local CLI",
                );
            },
        );
    }

    pub fn build_macos_blocks(&self) -> Vec<ViewBlock<DbCmd>> {
        let mut p = ViewPage::default();
        if self.is_dev_channel {
            pnote(
                &mut p,
                ViewTone::SecurityOrange,
                "Cloak Dev shares your Mac's live Darkbloom service",
                "Supported controls affect your Mac's shared Darkbloom daemon.",
            );
        }
        if self.locked || !self.net_ok {
            self.push_pause_banner(&mut p);
        }
        p.tabs(
            "darkbloom-subtab",
            [
                (0, "Serve"),
                (1, "Models"),
                (2, "Activity"),
                (3, "Hardware"),
            ]
            .into_iter()
            .map(|(v, l)| (l.into(), self.sub_tab == v, DbCmd::Tab(99, v)))
            .collect(),
        );
        self.push_draft_banner(&mut p);
        self.push_confirm_banner(&mut p);
        match self.sub_tab {
            1 => self.push_models(&mut p),
            2 => self.push_activity(&mut p),
            3 => self.push_hardware(&mut p),
            _ => self.push_serve(&mut p),
        }
        p.into_blocks()
    }

    pub fn build_non_host_blocks(&self, os: &str, arch: &str) -> Vec<ViewBlock<DbCmd>> {
        let note = if self.locked {
            "Unlock Cloak to open or copy links."
        } else if self.links_ok {
            "Opens https://darkbloom.dev in your browser after confirmation."
        } else {
            "Current privacy mode blocks external links."
        };
        let plat = match (os, arch) {
            ("windows", _) => "Windows".into(),
            ("linux", _) => "Linux".into(),
            ("macos", "x86_64") => "Intel Mac (macOS x86_64)".into(),
            (o, a) => format!("{o}/{a}"),
        };
        let mut p = ViewPage::default();
        pnote(
            &mut p,
            ViewTone::InfoBlue,
            format!("Running on {plat}"),
            "Darkbloom host serving requires an Apple Silicon Mac. Use Taskmarket for local tasks.",
        );
        if !self.links_ok {
            self.push_pause_banner(&mut p);
        }
        p.rows("darkbloom-nonhost-actions", |r| {
            r.acts(
                "Available Work & Funds Actions",
                note,
                vec![
                    act_p(DbCmd::OpenTaskmarket, false),
                    act_g(DbCmd::Funds),
                    act_b(DbCmd::Docs(true), !self.links_ok),
                    act_b(DbCmd::Copy(1, DOCS_URL.into()), self.locked),
                ],
            )
            .kv(
                "Host Platform",
                "Apple Silicon serving unavailable on this OS/arch.",
                format!("{os}/{arch}"),
            );
        });
        self.push_confirm_banner(&mut p);
        self.push_networks(&mut p, "macOS Apple Silicon");
        p.into_blocks()
    }
}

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

/// Builds synthetic BreakUI telemetry (`mode`: 1=Empty, 2=One, 3=Huge, 4=WorstCase).
pub fn build_break_ui_preview(
    mode: u8,
    net_ok: bool,
    win_30d: bool,
    worst_name: &str,
    worst_cjk: &str,
) -> DarkbloomTelemetry {
    if mode == 1 {
        return DarkbloomTelemetry {
            status: Some(
                json!({ "installed": true, "daemonRunning": false, "networkServingAllowed": net_ok }),
            ),
            ..Default::default()
        };
    }
    let mut r: Value = serde_json::from_str(PREVIEW_SEED).unwrap_or(Value::Null);
    let w = mode == 4;
    let n = match mode {
        3 => 30,
        2 => 1,
        _ => 2,
    };
    let big = if w { 999_999_990_000u64 } else { 4_250_000 };
    r["st"]["networkServingAllowed"] = json!(net_ok);
    r["st"]["actionGraph"]["stage"] = json!(if net_ok { "earning" } else { "serving_local" });
    r["st"]["actionGraph"]["downloadedModelCount"] = json!(2.min(n));
    r["st"]["actionGraph"]["eligibleModelCount"] = json!(n.min(20));
    r["earn"]["window"] = json!(if win_30d { "30d" } else { "7d" });
    if w {
        r["st"]["daemon"]["providerName"] = json!(format!("{worst_name} <b>raw</b>"));
        r["st"]["daemon"]["activity"]["requests"] = json!(9_999_999u64);
        r["st"]["daemon"]["activity"]["earningsMicroUsd"] = json!(big);
        r["hw"]["topology"]["chip"] = json!(format!("Apple M4 Ultra · {worst_name}"));
        r["hw"]["sample"]["gpu"]["utilization"] = json!(1.0);
        r["cool"]["temperature"] = json!(94.5);
        r["cool"]["fans"][0]["rpm"] = json!(5400.0);
        r["earn"]["cloud"]["balanceMicroUsd"] = json!(big);
        r["earn"]["cloud"]["machines"][0]["name"] = json!(worst_name);
    }
    let med = if w { big } else { 1_850_000 };
    let (mut ms, mut em) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        let id = if w && i == 0 {
            "mlx-community/UnbreakableSuperLongModelId-0123456789-4bit".into()
        } else {
            format!("qwen3-{i}")
        };
        let nm = if w && i == 0 {
            format!("{worst_cjk} · Qwen3")
        } else {
            format!("Preview MLX #{}", i + 1)
        };
        ms.push(json!({
            "id": id, "displayName": nm, "sizeGb": 8.2 + i as f64, "memoryGb": 10.0 + i as f64,
            "quantization": "4-bit", "contextLength": 131072, "downloaded": i < 2,
            "serving": i == 0, "loaded": i == 0, "eligible": i < 20, "network": true,
        }));
        em.push(json!({ "id": id, "byChip": [{ "chip": "Apple M4 Max", "medianMicroUsdPerMachineDay": med }] }));
    }
    let cat = json!({ "pinBudgetGb": 96.0, "chip": "Apple M4 Max", "models": ms, "networkEarnings": { "models": em } });
    let (models, pin_budget_gb) =
        parse_models(&cat, obj(obj(&r["st"], "daemon"), "autopilot"), net_ok);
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
