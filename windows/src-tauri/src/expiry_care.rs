//! zkAPI expiry care: reminders 10, 5, 2 and 1 day before the zkAPI deposit expires,
//! Venice API key reminders 7d and 1d before expiry, and opt-in automatic withdrawal
//! 3 days before expiry.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use cloak_core::CloakConfig;
use cloak_door::{PayQuote, WithdrawalFeeEstimate, ZkApiState, ZkApiWallet};
use serde::Serialize;
#[cfg(any(not(target_os = "linux"), test))]
use serde_json::json;
use tokio::time::MissedTickBehavior;

use crate::{CloakRuntime, funds, session_log};

const DAY: u64 = 24 * 60 * 60;
const AUTO_WITHDRAW_LEAD: u64 = 3 * DAY;
const LOOK_EVERY: Duration = Duration::from_secs(5 * 60);
const MARKS: [(u64, &str); 4] = [(10, "10d"), (5, "5d"), (2, "2d"), (1, "1d")];
const VENICE_KEY_MARKS: [(u64, &str); 2] = [(7, "7d"), (1, "1d")];
const ZKAPI_GROUP: &str = "expiry";
const VENICE_KEY_GROUP: &str = "venice-key-expiry";
const ATTENTION_TITLE: &str = "Auto-withdraw";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExpiryScheduleStatus { Scheduled, Cleared, Refused, Failed, Unverified }

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScheduleOutcome {
    pub status: ExpiryScheduleStatus, pub scheduled_count: usize, pub expected_count: usize, pub detail: String,
}

camel_struct!(@ser_eq pub struct ExpiryReminderDto { pub tag: &'static str, pub fire_at: DateTime<Utc>, pub title: &'static str });
camel_struct!(@ser_eq pub struct VeniceKeyExpiryCareDto {
    pub expires_at: DateTime<Utc>, pub status: ExpiryScheduleStatus, pub detail: String, pub reminders: Vec<ExpiryReminderDto>,
});
camel_struct!(@ser_eq pub struct ExpiryCareDto {
    pub status: ExpiryScheduleStatus, pub scheduled_count: usize, pub expected_count: usize,
    pub detail: String, pub auto_withdraw_before_expiry: bool, pub reminders: Vec<ExpiryReminderDto>,
    #[serde(skip_serializing_if = "Option::is_none")] pub venice_key_expiry: Option<VeniceKeyExpiryCareDto>,
});

#[derive(Debug, Default)]
struct TrackerInner {
    last_outcome: Option<ScheduleOutcome>,
    retry_requested: bool,
    venice_key_expiry: Option<u64>,
    venice_key_outcome: Option<ScheduleOutcome>,
}

#[derive(Debug, Default)]
pub struct ExpiryScheduleTracker { inner: Mutex<TrackerInner> }

impl ExpiryScheduleTracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, TrackerInner> { self.inner.lock().unwrap_or_else(PoisonError::into_inner) }
    pub(crate) fn record(&self, outcome: ScheduleOutcome) { let mut i = self.lock(); i.last_outcome = Some(outcome); i.retry_requested = false; }
    pub(crate) fn request_retry(&self) { self.lock().retry_requested = true; }
    fn take_retry_requested(&self) -> bool { std::mem::take(&mut self.lock().retry_requested) }
    fn last_outcome(&self) -> Option<ScheduleOutcome> { self.lock().last_outcome.clone() }
    fn venice_key_state(&self) -> (Option<u64>, Option<ScheduleOutcome>) { let i = self.lock(); (i.venice_key_expiry, i.venice_key_outcome.clone()) }
    fn record_venice_key(&self, expiry: Option<u64>, outcome: ScheduleOutcome) {
        let mut i = self.lock(); i.venice_key_expiry = expiry; i.venice_key_outcome = Some(outcome);
    }
}

pub(crate) fn parse_iso_expiry_secs(raw: Option<&str>) -> Option<u64> {
    let t = raw?.trim();
    if t.is_empty() { return None; }
    if let Ok(dt) = DateTime::parse_from_rfc3339(t) { return u64::try_from(dt.timestamp()).ok(); }
    chrono::NaiveDate::parse_from_str(t, "%Y-%m-%d").ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0)).and_then(|dt| u64::try_from(dt.and_utc().timestamp()).ok())
}

pub(crate) async fn sync_venice_key_expiry(runtime: &CloakRuntime, expiration_raw: Option<&str>) {
    let expiry = parse_iso_expiry_secs(expiration_raw);
    let (prev_expiry, prev_outcome) = runtime.expiry_schedule.venice_key_state();
    if prev_expiry == expiry && prev_outcome.as_ref().is_some_and(|o| !matches!(o.status, ExpiryScheduleStatus::Refused | ExpiryScheduleStatus::Failed)) {
        return;
    }
    let outcome = schedule_reminders_in_group(VENICE_KEY_GROUP, &venice_key_reminders(expiry, now())).await;
    runtime.expiry_schedule.record_venice_key(expiry, outcome);
}

pub(crate) fn sync_observed_expiry(runtime: &CloakRuntime, expiry: Option<u64>) {
    if runtime.door_state.config().deposit_expires != expiry {
        let updated = runtime.door_state.update_config(|cfg| cfg.deposit_expires = expiry);
        if let Err(err) = runtime.save_config_and_sync(&updated) { session_log::note("expiry", err.to_string()); return; }
        runtime.expiry_nudge.notify_one();
    } else if matches!(runtime.expiry_schedule.last_outcome().map(|o| o.status), Some(ExpiryScheduleStatus::Refused | ExpiryScheduleStatus::Failed)) {
        runtime.expiry_schedule.request_retry();
        runtime.expiry_nudge.notify_one();
    }
}

fn reminders_to_dtos(items: &[Reminder]) -> Vec<ExpiryReminderDto> {
    items.iter().filter_map(|i| Some(ExpiryReminderDto {
        tag: i.tag, fire_at: DateTime::from_timestamp(i64::try_from(i.at).ok()?, 0)?, title: i.title,
    })).collect()
}

pub(crate) fn care_snapshot(runtime: &CloakRuntime, observed_expiry: Option<u64>) -> ExpiryCareDto {
    let cfg = runtime.door_state.config();
    let reminder_dtos = reminders_to_dtos(&reminders(observed_expiry.or(cfg.deposit_expires), now()));
    let expected_count = reminder_dtos.len();
    let (status, scheduled_count, detail) = match runtime.expiry_schedule.last_outcome() {
        Some(o) => (o.status, o.scheduled_count, o.detail),
        None if expected_count == 0 => (ExpiryScheduleStatus::Cleared, 0, "No upcoming zkAPI deposit expiry reminders are scheduled.".to_string()),
        None if cfg!(windows) => (ExpiryScheduleStatus::Unverified, 0, "Cloak is syncing expiry reminders with Windows notifications.".to_string()),
        None => (ExpiryScheduleStatus::Unverified, 0, "Windows scheduled expiry alerts run on Windows.".to_string()),
    };
    let (venice_expiry, venice_outcome) = runtime.expiry_schedule.venice_key_state();
    let venice_key_expiry = venice_expiry.and_then(|secs| {
        let expires_at = DateTime::from_timestamp(i64::try_from(secs).ok()?, 0)?;
        let planned_key = reminders_to_dtos(&venice_key_reminders(Some(secs), now()));
        let (v_status, v_detail) = match venice_outcome {
            Some(o) => (o.status, o.detail),
            None if planned_key.is_empty() => (ExpiryScheduleStatus::Cleared, "No upcoming Venice API key expiry reminders are scheduled.".to_string()),
            None => (ExpiryScheduleStatus::Unverified, "Windows scheduled expiry alerts run on Windows.".to_string()),
        };
        Some(VeniceKeyExpiryCareDto { expires_at, status: v_status, detail: v_detail, reminders: planned_key })
    });
    ExpiryCareDto {
        status, scheduled_count, expected_count, detail,
        auto_withdraw_before_expiry: cfg.auto_withdraw_before_expiry, reminders: reminder_dtos, venice_key_expiry,
    }
}

pub fn spawn_expiry_guard(runtime: Arc<CloakRuntime>) {
    tauri::async_runtime::spawn(async move {
        let mut guard = Guard::default();
        let mut every = tokio::time::interval(LOOK_EVERY);
        every.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! { _ = every.tick() => {}, () = runtime.expiry_nudge.notified() => {} }
            guard.look(&runtime).await;
        }
    });
}

#[derive(Default)]
struct Guard {
    scheduled: Option<u64>,
    attempted: Option<u64>,
    last_notice_key: Option<(u64, u8, String)>,
    told_paused: bool,
}

impl Guard {
    async fn notify_once(&mut self, expiry: u64, kind: u8, eth_balance: &str, notice: &Notice) {
        let key = (expiry, kind, eth_balance.to_string());
        if self.last_notice_key.as_ref() != Some(&key) { self.last_notice_key = Some(key); show_attention(notice).await; }
    }

    async fn look(&mut self, runtime: &CloakRuntime) {
        let cfg = runtime.door_state.config();
        if runtime.expiry_schedule.take_retry_requested() || self.scheduled != cfg.deposit_expires {
            self.scheduled = cfg.deposit_expires;
            let outcome = schedule_reminders(&reminders(cfg.deposit_expires, now())).await;
            runtime.expiry_schedule.record(outcome);
        }
        let Some(expiry) = withdrawal_due(&cfg, now(), self.attempted) else { self.told_paused = false; return; };
        let Ok(client) = funds::zkapi_client(runtime) else { return; };
        let Ok(wallet) = client.read_wallet().await else { return; };
        if let Err(err) = funds::keep_deposit_expiry(runtime, &wallet) { session_log::note("expiry", err.to_string()); }
        let step = next_step(&wallet, chat_busy(runtime), expiry);
        if step == Step::Paused && !self.told_paused { show_attention(&Notice::Paused).await; }
        self.told_paused = step == Step::Paused;
        if step != Step::Withdraw { return; }
        let estimate = client.estimate_withdrawal_fee().await.ok();
        if !opted_in(&runtime.door_state.config(), expiry) || chat_busy(runtime) { return; }
        if let Some(notice) = fee_stop(estimate.as_ref()) {
            let kind = match notice { Notice::NeedsFee => 1, Notice::NotPrepared => 2, Notice::NoFee => 3, Notice::Short(_) => 6, _ => 7 };
            return self.notify_once(expiry, kind, &wallet.funding.eth_balance, &notice).await;
        }
        let Ok(quote) = client.quote_withdrawal(&wallet).await else {
            return self.notify_once(expiry, 4, &wallet.funding.eth_balance, &Notice::NotPrepared).await;
        };
        if short_of_fee(&wallet, &quote) {
            return self.notify_once(expiry, 5, &wallet.funding.eth_balance, &Notice::NeedsFee).await;
        }
        if !opted_in(&runtime.door_state.config(), expiry) { return; }
        self.attempted = Some(expiry);
        match client.approve_withdrawal(&quote.id).await {
            Ok(status) if status.phase != "waiting_funds" => {}
            _ => show_attention(&Notice::Attention).await,
        }
    }
}

fn now() -> u64 { u64::try_from(Utc::now().timestamp()).unwrap_or(0) }
fn chat_busy(runtime: &CloakRuntime) -> bool { runtime.chat_turns.lock().map_or(true, |t| !t.is_empty()) }

#[derive(Serialize)]
struct Reminder { tag: &'static str, at: u64, title: &'static str, body: String }

fn plan_reminders(expiry: Option<u64>, now: u64, marks: &[(u64, &'static str)], words: impl Fn(u64, &str) -> (&'static str, String)) -> Vec<Reminder> {
    let Some(expiry) = expiry.filter(|e| *e > now) else { return Vec::new(); };
    let Some(date) = i64::try_from(expiry).ok().and_then(|at| DateTime::from_timestamp(at, 0)) else { return Vec::new(); };
    let date = date.with_timezone(&Local).format("%b %-d, %Y").to_string();
    marks.iter().map(|&(d, tag)| (d, tag, expiry.saturating_sub(d * DAY))).filter(|(_, _, at)| *at > now)
        .map(|(d, tag, at)| { let (title, body) = words(d, &date); Reminder { tag, at, title, body } }).collect()
}

fn reminders(expiry: Option<u64>, now: u64) -> Vec<Reminder> {
    plan_reminders(expiry, now, &MARKS, |days, date| match days {
        10 => ("Deposit expiring", format!("Your zkAPI deposit expires in 10 days. Withdraw your unspent ETH in Private Cloud before {date}.")),
        5 => ("Deposit expiring", format!("Your zkAPI deposit expires in 5 days. Open Private Cloud and withdraw your deposit before {date}.")),
        2 => ("Action needed", "Your zkAPI deposit expires in 2 days. Withdraw now in Private Cloud so unspent ETH isn't claimed after expiry.".to_string()),
        _ => ("Final reminder", format!("Your zkAPI deposit expires in 24 hours. Withdraw your unspent ETH in Private Cloud before {date} so the operator can't claim it.")),
    })
}

fn opted_in(cfg: &CloakConfig, expiry: u64) -> bool {
    cfg.auto_withdraw_before_expiry && cfg.deposit_expires == Some(expiry) && funds::ensure_zkapi_wallet(cfg).is_ok()
}

fn withdrawal_due(cfg: &CloakConfig, now: u64, attempted: Option<u64>) -> Option<u64> {
    let expiry = cfg.deposit_expires?;
    (now >= expiry.saturating_sub(AUTO_WITHDRAW_LEAD) && attempted != Some(expiry) && opted_in(cfg, expiry)).then_some(expiry)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step { Wait, Paused, Withdraw }

fn next_step(wallet: &ZkApiWallet, busy: bool, expiry: u64) -> Step {
    if wallet.state() != ZkApiState::Ready || wallet.view.wallet.note.as_ref().map(|n| n.expiry_ts) != Some(expiry) || busy {
        return Step::Wait;
    }
    let chain = wallet.view.chain.as_ref();
    if chain.is_some_and(|c| c.paused) { return Step::Paused; }
    if chain.is_none_or(|c| c.note.as_ref().is_some_and(|n| n.status == "active")) { Step::Withdraw } else { Step::Wait }
}

fn fee_stop(estimate: Option<&WithdrawalFeeEstimate>) -> Option<Notice> {
    let Some(est) = estimate else { return Some(Notice::NoFee); };
    match est.shortfall_wei.parse::<u128>() { Ok(s) if s > 0 => Some(Notice::Short(eth_up(s))), _ => None }
}

fn short_of_fee(wallet: &ZkApiWallet, quote: &PayQuote) -> bool {
    let bal = wallet.view.chain.as_ref().and_then(|c| c.balance_wei.parse::<u128>().ok());
    matches!((bal, quote.required_fee_wei.parse::<u128>()), (Some(b), Ok(fee)) if b < fee)
}

fn eth_up(wei: u128) -> String {
    let micro = wei.div_ceil(1_000_000_000_000);
    let (whole, frac) = (micro / 1_000_000, micro % 1_000_000);
    if frac == 0 { format!("{whole} ETH") } else { format!("{whole}.{} ETH", format!("{frac:06}").trim_end_matches('0')) }
}

#[derive(Debug, PartialEq, Eq)]
enum Notice { Paused, NoFee, Short(String), NotPrepared, NeedsFee, Attention }

impl Notice {
    fn words(&self) -> String {
        match self {
            Self::Paused => "zkAPI withdrawals are temporarily paused by the operator. Check Private Cloud before your deposit expires.".to_string(),
            Self::NoFee => "Cloak couldn't check Ethereum gas fees for automatic zkAPI withdrawal. Open Private Cloud to withdraw before expiry.".to_string(),
            Self::Short(eth) => format!("Add at least {eth} more for Ethereum gas in Private Cloud, then withdraw your expiring zkAPI deposit."),
            Self::NotPrepared => "Cloak couldn't prepare your automatic zkAPI withdrawal. Open Private Cloud to withdraw before expiry.".to_string(),
            Self::NeedsFee => "Add a small amount of ETH for Ethereum gas in Private Cloud, then withdraw your expiring zkAPI deposit.".to_string(),
            Self::Attention => "Automatic zkAPI withdrawal needs your attention in Private Cloud before the 30-day limit.".to_string(),
        }
    }
}

fn venice_key_reminders(expiration: Option<u64>, now: u64) -> Vec<Reminder> {
    plan_reminders(expiration, now, &VENICE_KEY_MARKS, |days, date| match days {
        7 => ("Venice API key expires in 7 days", format!("Rotate your Venice Inference key at venice.ai/settings/api and save it in Cloak Private Cloud before {date}.")),
        _ => ("Venice API key expires tomorrow", format!("Replace your Venice Inference key in Cloak Private Cloud before {date} so DIEM daily credits keep working.")),
    })
}

async fn schedule_reminders(reminders: &[Reminder]) -> ScheduleOutcome { schedule_reminders_in_group(ZKAPI_GROUP, reminders).await }
async fn schedule_reminders_in_group(group: &'static str, reminders: &[Reminder]) -> ScheduleOutcome {
    #[cfg(target_os = "linux")]
    { schedule_linux_reminders(group, reminders).await }
    #[cfg(not(target_os = "linux"))]
    { run_schedule_script(SCHEDULE_SCRIPT, &json!({ "group": group, "reminders": reminders }).to_string(), reminders.len()).await }
}
async fn show_attention(notice: &Notice) {
    #[cfg(target_os = "linux")]
    { let _ = send_linux_notice(ATTENTION_TITLE, &notice.words()).await; }
    #[cfg(not(target_os = "linux"))]
    { run_notice_script(ATTENTION_SCRIPT, &json!({ "title": ATTENTION_TITLE, "body": notice.words() }).to_string()).await; }
}

#[cfg_attr(not(windows), allow(dead_code))]
const SCHEDULE_SCRIPT: &str = "$ErrorActionPreference='Stop';try{[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null;[Windows.Data.Xml.Dom.XmlDocument,Windows.Data.Xml.Dom.XmlDocument,ContentType=WindowsRuntime]|Out-Null;$n=[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('sh.regents.cloak');$d=ConvertFrom-Json $env:CLOAK_NOTICES;$g=[string]$d.group;if([string]::IsNullOrWhiteSpace($g)){$g='expiry'};foreach($o in @($n.GetScheduledToastNotifications())){if($null -ne $o -and $o.Group -eq $g){$n.RemoveFromSchedule($o)}};$items=@();if($null -ne $d.reminders){$items=@($d.reminders)};if($items.Count -eq 0){'Cleared'}else{$st=[string]$n.Setting;if($st -in @('DisabledForApplication','DisabledForUser','DisabledByGroupPolicy','DisabledByManifest')){$st}else{foreach($r in $items){$x=New-Object Windows.Data.Xml.Dom.XmlDocument;$x.LoadXml('<toast><visual><binding template=''ToastGeneric''><text></text><text></text></binding></visual></toast>');$t=$x.GetElementsByTagName('text');$t.Item(0).AppendChild($x.CreateTextNode([string]$r.title))|Out-Null;$t.Item(1).AppendChild($x.CreateTextNode([string]$r.body))|Out-Null;$toast=[Windows.UI.Notifications.ScheduledToastNotification]::new($x,[DateTimeOffset]::FromUnixTimeSeconds([long]$r.at));$toast.Tag=[string]$r.tag;$toast.Group=$g;$n.AddToSchedule($toast)};$c=0;foreach($s in @($n.GetScheduledToastNotifications())){if($null -ne $s -and $s.Group -eq $g){$c++}};'Scheduled:'+[string]$c}}}catch{'Error: '+$_.Exception.Message}";

#[cfg_attr(not(windows), allow(dead_code))]
const ATTENTION_SCRIPT: &str = "$ErrorActionPreference='Stop';try{[Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]|Out-Null;[Windows.Data.Xml.Dom.XmlDocument,Windows.Data.Xml.Dom.XmlDocument,ContentType=WindowsRuntime]|Out-Null;$n=[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('sh.regents.cloak');$d=ConvertFrom-Json $env:CLOAK_NOTICES;$x=New-Object Windows.Data.Xml.Dom.XmlDocument;$x.LoadXml('<toast><visual><binding template=''ToastGeneric''><text></text><text></text></binding></visual></toast>');$t=$x.GetElementsByTagName('text');$t.Item(0).AppendChild($x.CreateTextNode([string]$d.title))|Out-Null;$t.Item(1).AppendChild($x.CreateTextNode([string]$d.body))|Out-Null;$toast=[Windows.UI.Notifications.ToastNotification]::new($x);$toast.Tag='autowithdraw';$toast.Group='expiry';$n.Show($toast);'Done'}catch{'Error: '+$_.Exception.Message}";

#[cfg_attr(not(windows), allow(dead_code))]
fn parse_schedule_outcome(answer: &str, expected: usize) -> ScheduleOutcome {
    let failed = |c: usize, d: String| ScheduleOutcome { status: ExpiryScheduleStatus::Failed, scheduled_count: c, expected_count: expected, detail: d };
    if answer == "Cleared" && expected == 0 {
        return ScheduleOutcome { status: ExpiryScheduleStatus::Cleared, scheduled_count: 0, expected_count: 0, detail: "No upcoming zkAPI deposit expiry reminders are scheduled.".to_string() };
    }
    if let Some(count) = answer.strip_prefix("Scheduled:").and_then(|r| r.trim().parse::<usize>().ok()) {
        if expected > 0 && count >= expected {
            return ScheduleOutcome {
                status: ExpiryScheduleStatus::Scheduled, scheduled_count: count, expected_count: expected,
                detail: format!("Windows verified {count} of {expected} scheduled expiry reminders (delivered even when Cloak is closed)."),
            };
        }
        return failed(count, format!("Windows kept {count} of {expected} expiry reminders. Check Windows notification settings and try Test Alert."));
    }
    if let Some(reason) = crate::platform_io::toast_refusal_reason(answer) {
        return ScheduleOutcome { status: ExpiryScheduleStatus::Refused, scheduled_count: 0, expected_count: expected, detail: reason.to_string() };
    }
    failed(0, answer.strip_prefix("Error: ").map_or_else(
        || "Windows gave no clear answer when scheduling expiry reminders.".to_string(),
        |r| format!("Windows didn't schedule expiry reminders: {r}"),
    ))
}

#[cfg(windows)]
async fn run_schedule_script(script: &'static str, input: &str, expected: usize) -> ScheduleOutcome {
    match crate::platform_io::run_powershell(script, Some(("CLOAK_NOTICES", std::ffi::OsStr::new(input)))).await {
        Ok(answer) => {
            let outcome = parse_schedule_outcome(&answer, expected);
            if matches!(outcome.status, ExpiryScheduleStatus::Refused | ExpiryScheduleStatus::Failed) { session_log::note("expiry", outcome.detail.as_str()); }
            outcome
        }
        Err(reason) => {
            session_log::note("expiry", reason.as_str());
            ScheduleOutcome { status: ExpiryScheduleStatus::Failed, scheduled_count: 0, expected_count: expected, detail: reason }
        }
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
async fn run_schedule_script(_script: &'static str, _input: &str, expected: usize) -> ScheduleOutcome {
    if expected == 0 {
        ScheduleOutcome { status: ExpiryScheduleStatus::Cleared, scheduled_count: 0, expected_count: 0, detail: "No upcoming zkAPI deposit expiry reminders are scheduled.".to_string() }
    } else {
        ScheduleOutcome { status: ExpiryScheduleStatus::Unverified, scheduled_count: 0, expected_count: expected, detail: "Scheduled expiry alerts run natively on Windows and Linux.".to_string() }
    }
}
#[cfg(windows)]
async fn run_notice_script(script: &'static str, input: &str) {
    match crate::platform_io::run_powershell(script, Some(("CLOAK_NOTICES", std::ffi::OsStr::new(input)))).await {
        Ok(answer) if answer == "Done" => {}
        Ok(answer) | Err(answer) => session_log::note("expiry", answer),
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
async fn run_notice_script(_script: &'static str, _input: &str) {}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn sanitize_systemd_token(raw: &str) -> String {
    let out: String = raw.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(32).collect();
    if out.is_empty() { "expiry".to_string() } else { out }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn systemd_escape_arg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\r' | '\n' | '\0' => out.push(' '),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn render_linux_systemd_units(group: &str, r: &Reminder, notify_bin: &str) -> Option<(String, String, String)> {
    let dt = DateTime::from_timestamp(i64::try_from(r.at).ok()?, 0)?;
    let stem = format!("cloak-expiry-{}-{}", sanitize_systemd_token(group), sanitize_systemd_token(r.tag));
    let service = format!(
        "[Unit]\nDescription=Regents Cloak expiry reminder ({}/{})\n\n[Service]\nType=oneshot\nExecStart=\"{}\" --app-name=\"Regents Cloak\" --urgency=critical --icon=dialog-warning \"{}\" \"{}\"\n",
        sanitize_systemd_token(group), sanitize_systemd_token(r.tag),
        systemd_escape_arg(notify_bin), systemd_escape_arg(r.title), systemd_escape_arg(&r.body),
    );
    let timer = format!(
        "[Unit]\nDescription=Regents Cloak expiry timer ({}/{})\n\n[Timer]\nOnCalendar={} UTC\nPersistent=true\nUnit={stem}.service\n\n[Install]\nWantedBy=timers.target\n",
        sanitize_systemd_token(group), sanitize_systemd_token(r.tag), dt.format("%Y-%m-%d %H:%M:%S"),
    );
    Some((stem, service, timer))
}

#[cfg(target_os = "linux")]
fn linux_notify_send_path() -> Option<&'static str> {
    ["/usr/bin/notify-send", "/bin/notify-send", "/usr/local/bin/notify-send"].into_iter().find(|p| std::path::Path::new(p).is_file())
}

#[cfg(target_os = "linux")]
async fn run_systemctl_user(args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = tokio::process::Command::new("systemctl");
    cmd.arg("--user").args(args);
    crate::platform_io::run_bounded(cmd, Duration::from_secs(10)).await
}

#[cfg(target_os = "linux")]
async fn schedule_linux_reminders(group: &'static str, reminders: &[Reminder]) -> ScheduleOutcome {
    let expected = reminders.len();
    let unit_dir = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty()).map(std::path::PathBuf::from)
        .or_else(|| cloak_core::user_home_dir().map(|h| h.join(".config")))
        .map(|c| c.join("systemd").join("user"));
    let Some(unit_dir) = unit_dir else {
        return ScheduleOutcome { status: ExpiryScheduleStatus::Unverified, scheduled_count: 0, expected_count: expected, detail: "Could not locate ~/.config/systemd/user for expiry timers.".into() };
    };
    let prefix = format!("cloak-expiry-{}-", sanitize_systemd_token(group));
    if let Ok(entries) = std::fs::read_dir(&unit_dir) {
        for path in entries.flatten().map(|e| e.path()) {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue; };
            if !name.starts_with(&prefix) { continue; }
            if name.ends_with(".timer") { let _ = run_systemctl_user(&["disable", "--now", name]).await; }
            if name.ends_with(".timer") || name.ends_with(".service") { let _ = std::fs::remove_file(&path); }
        }
    }
    if expected == 0 {
        let _ = run_systemctl_user(&["daemon-reload"]).await;
        return ScheduleOutcome { status: ExpiryScheduleStatus::Cleared, scheduled_count: 0, expected_count: 0, detail: "No upcoming zkAPI deposit expiry reminders are scheduled.".into() };
    }
    let Some(notify_bin) = linux_notify_send_path() else {
        return ScheduleOutcome { status: ExpiryScheduleStatus::Failed, scheduled_count: 0, expected_count: expected, detail: "Install libnotify (notify-send) so Linux can deliver scheduled expiry alerts.".into() };
    };
    if let Err(err) = cloak_core::make_owner_only_dir(&unit_dir) {
        return ScheduleOutcome { status: ExpiryScheduleStatus::Failed, scheduled_count: 0, expected_count: expected, detail: format!("Couldn't create systemd user timer folder: {err}") };
    }
    let mut timer_names = Vec::with_capacity(expected);
    for r in reminders {
        let Some((stem, service, timer)) = render_linux_systemd_units(group, r, notify_bin) else { continue; };
        if cloak_core::write_owner_only_atomically(&unit_dir.join(format!("{stem}.service")), service.as_bytes()).is_err()
            || cloak_core::write_owner_only_atomically(&unit_dir.join(format!("{stem}.timer")), timer.as_bytes()).is_err()
        {
            return ScheduleOutcome { status: ExpiryScheduleStatus::Failed, scheduled_count: 0, expected_count: expected, detail: "Couldn't write systemd user timer files for expiry reminders.".into() };
        }
        timer_names.push(format!("{stem}.timer"));
    }
    match run_systemctl_user(&["daemon-reload"]).await {
        Ok(out) if out.status.success() => {}
        _ => return ScheduleOutcome { status: ExpiryScheduleStatus::Unverified, scheduled_count: 0, expected_count: expected, detail: "systemd user session is unavailable (headless or non-systemd session); expiry timers were written but not activated.".into() },
    }
    let mut scheduled = 0usize;
    for name in &timer_names {
        if run_systemctl_user(&["enable", "--now", name]).await.is_ok_and(|o| o.status.success()) { scheduled += 1; }
    }
    if scheduled >= expected {
        ScheduleOutcome { status: ExpiryScheduleStatus::Scheduled, scheduled_count: scheduled, expected_count: expected, detail: format!("systemd verified {scheduled} of {expected} persistent expiry timers (delivered even when Cloak is closed).") }
    } else {
        ScheduleOutcome { status: ExpiryScheduleStatus::Failed, scheduled_count: scheduled, expected_count: expected, detail: format!("systemd activated {scheduled} of {expected} expiry timers. Check `systemctl --user list-timers` and try Test Alert.") }
    }
}

#[cfg(target_os = "linux")]
pub(crate) async fn send_linux_notice(title: &str, body: &str) -> Result<(), String> {
    if let Some(bin) = linux_notify_send_path() {
        let mut cmd = tokio::process::Command::new(bin);
        cmd.args(["--app-name=Regents Cloak", "--urgency=critical", "--icon=dialog-warning", title, body]);
        if let Ok(out) = crate::platform_io::run_bounded(cmd, Duration::from_secs(10)).await && out.status.success() {
            return Ok(());
        }
    }
    let mut gdbus = tokio::process::Command::new("gdbus");
    gdbus.args([
        "call", "--session", "--dest", "org.freedesktop.Notifications",
        "--object-path", "/org/freedesktop/Notifications", "--method", "org.freedesktop.Notifications.Notify",
        "Regents Cloak", "0", "dialog-warning", title, body, "[]", "{}", "8000",
    ]);
    match crate::platform_io::run_bounded(gdbus, Duration::from_secs(10)).await {
        Ok(out) if out.status.success() => Ok(()),
        _ => Err("Install libnotify (notify-send) or ensure your desktop notification daemon is running.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloak_core::{CURRENT_WALLET_TERMS_VERSION, SecurityProfile};

    const EXPIRY: u64 = 1_800_000_000;

    fn opted_in_cfg() -> CloakConfig {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.wallet_terms_version = CURRENT_WALLET_TERMS_VERSION;
        cfg.auto_withdraw_before_expiry = true;
        cfg.deposit_expires = Some(EXPIRY);
        cfg
    }
    fn wallet(view: serde_json::Value, phase: &str) -> ZkApiWallet {
        ZkApiWallet {
            view: serde_json::from_value(view).unwrap(),
            funding: serde_json::from_value(json!({"address": "0x1111111111111111111111111111111111111111", "chain_id": 1, "eth_balance": "0", "phase": "active"})).unwrap(),
            withdrawal: serde_json::from_value(json!({"eth_balance": "0", "private_balance": 1_000_000, "note_id": 7, "phase": phase})).unwrap(),
            returning: serde_json::from_value(json!({"eth_balance": "0", "phase": "ready"})).unwrap(),
        }
    }
    fn view(pending: bool, chain: serde_json::Value) -> serde_json::Value {
        json!({"wallet": {"has_note": true, "pending_request": pending, "note": {"note_id": 7, "expiry_ts": EXPIRY}}, "chain": chain})
    }
    fn chain(paused: bool, status: &str) -> serde_json::Value {
        json!({"block": 1, "time": 1, "paused": paused, "balance_wei": "5000", "note": {"status": status, "expiry_ts": EXPIRY}})
    }
    fn ready() -> ZkApiWallet { wallet(view(false, chain(false, "active")), "ready") }
    fn estimate(shortfall_wei: &str) -> WithdrawalFeeEstimate {
        WithdrawalFeeEstimate { balance_wei: "5000".into(), gas_limit: 21_000, expected_fee_wei: "1000".into(), required_fee_wei: "2000".into(), fee_reserve_wei: "1000".into(), shortfall_wei: shortfall_wei.into() }
    }
    fn quote(fee: &str) -> PayQuote {
        serde_json::from_value(json!({"id": "q1", "kind": "withdrawal", "amount": 1_000_000, "principal_wei": "1000000000000000", "required_fee_wei": fee, "required_total_wei": fee, "shortfall_wei": "0", "expires_at": 0})).unwrap()
    }
    fn marks(expiry: Option<u64>, now: u64) -> Vec<(&'static str, u64)> { reminders(expiry, now).into_iter().map(|r| (r.tag, r.at)).collect() }

    #[test]
    fn reminders_come_10_5_2_and_1_days_before_expiry_and_only_while_ahead() {
        assert_eq!(marks(Some(EXPIRY), EXPIRY - 30 * DAY), vec![("10d", EXPIRY - 10 * DAY), ("5d", EXPIRY - 5 * DAY), ("2d", EXPIRY - 2 * DAY), ("1d", EXPIRY - DAY)]);
        assert_eq!(marks(Some(EXPIRY), EXPIRY - 4 * DAY), vec![("2d", EXPIRY - 2 * DAY), ("1d", EXPIRY - DAY)]);
        assert_eq!(marks(Some(EXPIRY), EXPIRY - 2 * DAY), vec![("1d", EXPIRY - DAY)]);
        assert!(marks(Some(EXPIRY), EXPIRY - DAY).is_empty() && marks(Some(EXPIRY), EXPIRY + 1).is_empty() && marks(None, EXPIRY - 30 * DAY).is_empty());
    }

    #[test]
    fn the_withdrawal_is_due_from_exactly_3_days_before_expiry() {
        let (cfg, at) = (opted_in_cfg(), EXPIRY - 3 * DAY);
        assert_eq!((withdrawal_due(&cfg, at - 1, None), withdrawal_due(&cfg, at, None), withdrawal_due(&cfg, EXPIRY + DAY, None)), (None, Some(EXPIRY), Some(EXPIRY)));
        let mut none = opted_in_cfg(); none.deposit_expires = None;
        assert_eq!(withdrawal_due(&none, at, None), None);
    }

    #[test]
    fn the_withdrawal_never_runs_with_the_switch_off_under_local_only_or_without_wallet_terms() {
        let at = EXPIRY - 3 * DAY;
        let mut off = opted_in_cfg(); off.auto_withdraw_before_expiry = false;
        let mut local = opted_in_cfg(); local.set_security_profile(SecurityProfile::LocalOnly);
        let mut unsigned = opted_in_cfg(); unsigned.wallet_terms_version = 0;
        let mut anon = opted_in_cfg(); anon.set_security_profile(SecurityProfile::AnonCloud);
        assert_eq!((withdrawal_due(&off, at, None), withdrawal_due(&local, at, None), withdrawal_due(&unsigned, at, None), withdrawal_due(&anon, at, None)), (None, None, None, Some(EXPIRY)));
    }

    #[test]
    fn one_deposit_is_withdrawn_automatically_at_most_once() {
        let (cfg, at) = (opted_in_cfg(), EXPIRY - 3 * DAY);
        assert_eq!((withdrawal_due(&cfg, at, Some(EXPIRY)), withdrawal_due(&cfg, EXPIRY + DAY, Some(EXPIRY)), withdrawal_due(&cfg, at, Some(EXPIRY - 30 * DAY))), (None, None, Some(EXPIRY)));
        assert!(opted_in(&cfg, EXPIRY) && !opted_in(&cfg, EXPIRY + DAY));
        let mut off = opted_in_cfg(); off.auto_withdraw_before_expiry = false;
        assert!(!opted_in(&off, EXPIRY));
    }

    #[test]
    fn the_withdrawal_waits_for_an_idle_ready_deposit_active_on_the_chain() {
        assert_eq!(next_step(&ready(), false, EXPIRY), Step::Withdraw);
        assert_eq!(next_step(&ready(), true, EXPIRY), Step::Wait);
        assert_eq!(next_step(&ready(), false, EXPIRY + DAY), Step::Wait);
        assert_eq!(next_step(&wallet(view(true, chain(false, "active")), "ready"), false, EXPIRY), Step::Wait);
        assert_eq!(next_step(&wallet(view(false, chain(false, "active")), "quoted"), false, EXPIRY), Step::Wait);
        assert_eq!(next_step(&wallet(view(false, chain(true, "active")), "ready"), false, EXPIRY), Step::Paused);
        assert_eq!(next_step(&wallet(view(false, chain(false, "pending_withdrawal")), "ready"), false, EXPIRY), Step::Wait);
        assert_eq!(next_step(&wallet(view(false, serde_json::Value::Null), "ready"), false, EXPIRY), Step::Withdraw);
    }

    #[test]
    fn the_gas_checks_stop_the_withdrawal_before_it_is_quoted_or_signed() {
        assert_eq!((fee_stop(None), fee_stop(Some(&estimate("0")))), (Some(Notice::NoFee), None));
        assert!(matches!(fee_stop(Some(&estimate("1"))), Some(Notice::Short(_))));
        assert!(short_of_fee(&ready(), &quote("5001")) && !short_of_fee(&ready(), &quote("5000")));
        assert!(!short_of_fee(&wallet(view(false, serde_json::Value::Null), "ready"), &quote("1")));
    }

    #[test]
    fn a_gas_shortfall_is_rounded_up_to_a_millionth_of_an_eth() {
        assert_eq!((eth_up(1), eth_up(1_500_000_000_000_000), eth_up(1_500_000_000_000_001), eth_up(2_000_000_000_000_000_000)),
            ("0.000001 ETH".into(), "0.0015 ETH".into(), "0.001501 ETH".into(), "2 ETH".into()));
    }

    #[test]
    fn schedule_answers_verify_count_and_report_windows_refusals() {
        let ok = parse_schedule_outcome("Scheduled:4", 4);
        assert_eq!((ok.status, ok.scheduled_count, ok.expected_count), (ExpiryScheduleStatus::Scheduled, 4, 4));
        let partial = parse_schedule_outcome("Scheduled:2", 4);
        assert_eq!((partial.status, partial.scheduled_count, partial.expected_count), (ExpiryScheduleStatus::Failed, 2, 4));
        assert_eq!(parse_schedule_outcome("Cleared", 0).status, ExpiryScheduleStatus::Cleared);
        for s in ["DisabledForApplication", "DisabledForUser", "DisabledByGroupPolicy", "DisabledByManifest"] {
            let r = parse_schedule_outcome(s, 4);
            assert_eq!((r.status, r.scheduled_count), (ExpiryScheduleStatus::Refused, 0), "{s}");
        }
        let err = parse_schedule_outcome("Error: Access denied.", 4);
        assert_eq!(err.status, ExpiryScheduleStatus::Failed);
        assert!(err.detail.contains("Access denied."));
        let tracker = ExpiryScheduleTracker::default();
        tracker.record(err);
        assert!(!tracker.take_retry_requested());
        tracker.request_retry();
        assert!(tracker.take_retry_requested() && !tracker.take_retry_requested());
    }

    #[test]
    fn venice_key_reminders_schedule_7d_and_1d_ahead_and_parse_iso_dates() {
        let m: Vec<_> = venice_key_reminders(Some(EXPIRY), EXPIRY - 14 * DAY).into_iter().map(|r| (r.tag, r.at)).collect();
        assert_eq!(m, vec![("7d", EXPIRY - 7 * DAY), ("1d", EXPIRY - DAY)]);
        let near: Vec<_> = venice_key_reminders(Some(EXPIRY), EXPIRY - 3 * DAY).into_iter().map(|r| r.tag).collect();
        assert_eq!(near, vec!["1d"]);
        assert!(venice_key_reminders(Some(EXPIRY), EXPIRY - DAY).is_empty() && venice_key_reminders(None, EXPIRY - 14 * DAY).is_empty());
        assert!(parse_iso_expiry_secs(Some("2027-01-15T00:00:00Z")).is_some() && parse_iso_expiry_secs(Some("2027-01-15T00:00:00.000Z")).is_some() && parse_iso_expiry_secs(Some("2027-01-15")).is_some());
        assert_eq!((parse_iso_expiry_secs(Some("")), parse_iso_expiry_secs(Some("not-a-date")), parse_iso_expiry_secs(None)), (None, None, None));
    }

    #[tokio::test]
    async fn transient_fee_or_quote_failure_does_not_burn_attempt_and_deduplicates_notices() {
        let (mut guard, cfg, at) = (Guard::default(), opted_in_cfg(), EXPIRY - 3 * DAY);
        guard.notify_once(EXPIRY, 1, "0.0001", &Notice::NeedsFee).await;
        assert_eq!((guard.attempted, &guard.last_notice_key, withdrawal_due(&cfg, at, guard.attempted)), (None, &Some((EXPIRY, 1, "0.0001".into())), Some(EXPIRY)));
        guard.notify_once(EXPIRY, 1, "0.0001", &Notice::NeedsFee).await;
        assert_eq!(guard.last_notice_key, Some((EXPIRY, 1, "0.0001".into())));
        guard.notify_once(EXPIRY, 4, "0.005", &Notice::NotPrepared).await;
        assert_eq!((guard.attempted, &guard.last_notice_key, withdrawal_due(&cfg, at, guard.attempted)), (None, &Some((EXPIRY, 4, "0.005".into())), Some(EXPIRY)));
    }

    #[test]
    fn linux_systemd_timer_units_format_utc_and_escape_specials() {
        let r = Reminder { tag: "10d", at: 1_800_000_000, title: "Deposit 100% \"urgent\"", body: "Line1\nLine2 \\path".into() };
        let (stem, svc, timer) = render_linux_systemd_units("expiry/../bad", &r, "/usr/bin/notify-send").unwrap();
        assert_eq!(stem, "cloak-expiry-expirybad-10d");
        assert!(svc.contains("ExecStart=\"/usr/bin/notify-send\"") && svc.contains("100%% \\\"urgent\\\"") && svc.contains("Line1 Line2 \\\\path"));
        assert!(timer.contains("OnCalendar=2027-01-15 08:00:00 UTC") && timer.contains("Persistent=true") && timer.contains("Unit=cloak-expiry-expirybad-10d.service"));
    }
}
