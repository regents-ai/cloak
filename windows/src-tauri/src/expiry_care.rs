//! zkAPI expiry care (plan row 130): reminders 10, 5, 2 and 1 day before the zkAPI
//! deposit expires, and, when the person switched it on, one automatic withdrawal to their
//! own funding wallet 3 days before (the Mac's `ExpiryGuard`, in CloakChat and RegentsCloak).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Local, Utc};
use cloak_core::CloakConfig;
use cloak_door::{PayQuote, WithdrawalFeeEstimate, ZkApiState, ZkApiWallet};
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, State};
use tokio::time::MissedTickBehavior;

use crate::contract::AppStateSnapshot;
use crate::{AppError, CloakRuntime, funds, session_log, sync_tray_and_emit};

const DAY: u64 = 24 * 60 * 60;
/// The automatic withdrawal runs from this long before the deposit expires (`autoWithdrawLead`).
const AUTO_WITHDRAW_LEAD: u64 = 3 * DAY;
/// How often the guard looks while Cloak runs; a change of the switch or of the kept
/// expiry wakes it at once.
const LOOK_EVERY: Duration = Duration::from_secs(5 * 60);
/// The days before expiry each reminder comes, with its tag (`notificationIDs`).
const MARKS: [(u64, &str); 4] = [(10, "10d"), (5, "5d"), (2, "2d"), (1, "1d")];
/// Venice API key expiration reminders (`ExpiryGuard.veniceKeyExpiryIDs`).
const VENICE_KEY_MARKS: [(u64, &str); 2] = [(7, "7d"), (1, "1d")];
const ZKAPI_GROUP: &str = "expiry";
const VENICE_KEY_GROUP: &str = "venice-key-expiry";
const ATTENTION_TITLE: &str = "Auto-withdraw";

/// Outcome of registering or clearing zkAPI expiry reminders in Windows notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExpiryScheduleStatus {
    Scheduled,
    Cleared,
    Refused,
    Failed,
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScheduleOutcome {
    pub status: ExpiryScheduleStatus,
    pub scheduled_count: usize,
    pub expected_count: usize,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpiryReminderDto {
    pub tag: &'static str,
    pub fire_at: DateTime<Utc>,
    pub title: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VeniceKeyExpiryCareDto {
    pub expires_at: DateTime<Utc>,
    pub status: ExpiryScheduleStatus,
    pub detail: String,
    pub reminders: Vec<ExpiryReminderDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpiryCareDto {
    pub status: ExpiryScheduleStatus,
    pub scheduled_count: usize,
    pub expected_count: usize,
    pub detail: String,
    pub auto_withdraw_before_expiry: bool,
    pub reminders: Vec<ExpiryReminderDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub venice_key_expiry: Option<VeniceKeyExpiryCareDto>,
}

#[derive(Debug, Default)]
struct TrackerInner {
    last_outcome: Option<ScheduleOutcome>,
    retry_requested: bool,
    venice_key_expiry: Option<u64>,
    venice_key_outcome: Option<ScheduleOutcome>,
}

/// Session tracker bridging `expiry_care` scheduling with Trust & Proofs.
#[derive(Debug, Default)]
pub struct ExpiryScheduleTracker {
    inner: Mutex<TrackerInner>,
}

impl ExpiryScheduleTracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, TrackerInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn record(&self, outcome: ScheduleOutcome) {
        let mut inner = self.lock();
        inner.last_outcome = Some(outcome);
        inner.retry_requested = false;
    }

    pub(crate) fn request_retry(&self) {
        self.lock().retry_requested = true;
    }

    fn take_retry_requested(&self) -> bool {
        let mut inner = self.lock();
        std::mem::take(&mut inner.retry_requested)
    }

    fn last_outcome(&self) -> Option<ScheduleOutcome> {
        self.lock().last_outcome.clone()
    }

    fn venice_key_state(&self) -> (Option<u64>, Option<ScheduleOutcome>) {
        let inner = self.lock();
        (inner.venice_key_expiry, inner.venice_key_outcome.clone())
    }

    fn record_venice_key(&self, expiry: Option<u64>, outcome: ScheduleOutcome) {
        let mut inner = self.lock();
        inner.venice_key_expiry = expiry;
        inner.venice_key_outcome = Some(outcome);
    }
}

/// Parses an ISO-8601 / RFC3339 or `YYYY-MM-DD` key expiration string returned by
/// Venice `GET /api_keys/rate_limits` into a Unix timestamp in seconds.
pub(crate) fn parse_iso_expiry_secs(raw: Option<&str>) -> Option<u64> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return u64::try_from(dt.timestamp()).ok();
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        && let Some(dt) = date.and_hms_opt(0, 0, 0)
    {
        return u64::try_from(dt.and_utc().timestamp()).ok();
    }
    None
}

/// Schedules or clears Windows local notifications (7d and 1d before expiry) for a
/// Venice Inference API key carrying a `keyExpiration` date, matching Mac
/// `VeniceKeyExpiryReminders`. Always clears pending key alerts when removed.
pub(crate) async fn sync_venice_key_expiry(runtime: &CloakRuntime, expiration_raw: Option<&str>) {
    let expiry = parse_iso_expiry_secs(expiration_raw);
    let (prev_expiry, prev_outcome) = runtime.expiry_schedule.venice_key_state();
    if prev_expiry == expiry
        && prev_outcome.as_ref().is_some_and(|o| {
            !matches!(
                o.status,
                ExpiryScheduleStatus::Refused | ExpiryScheduleStatus::Failed
            )
        })
    {
        return;
    }
    let planned = venice_key_reminders(expiry, now());
    let outcome = schedule_reminders_in_group(VENICE_KEY_GROUP, &planned).await;
    runtime.expiry_schedule.record_venice_key(expiry, outcome);
}

/// Syncs an expiry timestamp observed by Trust & Proofs into `config.json` and wakes the
/// background expiry guard so Windows scheduled reminders stay current even if Funds wasn't opened.
pub(crate) fn sync_observed_expiry(runtime: &CloakRuntime, expiry: Option<u64>) {
    let current = runtime.door_state.config().deposit_expires;
    if current != expiry {
        let updated_cfg = runtime.door_state.update_config(|cfg| {
            cfg.deposit_expires = expiry;
        });
        if let Err(err) = runtime.save_config_and_sync(&updated_cfg) {
            session_log::note("expiry", err.to_string());
            return;
        }
        runtime.expiry_nudge.notify_one();
    } else if matches!(
        runtime
            .expiry_schedule
            .last_outcome()
            .map(|outcome| outcome.status),
        Some(ExpiryScheduleStatus::Refused | ExpiryScheduleStatus::Failed)
    ) {
        runtime.expiry_schedule.request_retry();
        runtime.expiry_nudge.notify_one();
    }
}

/// Builds the live expiry-care view for Trust & Proofs (`ExpiryCard`).
pub(crate) fn care_snapshot(
    runtime: &CloakRuntime,
    observed_expiry: Option<u64>,
) -> ExpiryCareDto {
    let cfg = runtime.door_state.config();
    let effective_expiry = observed_expiry.or(cfg.deposit_expires);
    let planned = reminders(effective_expiry, now());
    let reminder_dtos: Vec<ExpiryReminderDto> = planned
        .iter()
        .filter_map(|item| {
            let secs = i64::try_from(item.at).ok()?;
            let fire_at = DateTime::from_timestamp(secs, 0)?;
            Some(ExpiryReminderDto {
                tag: item.tag,
                fire_at,
                title: item.title,
            })
        })
        .collect();
    let expected_count = reminder_dtos.len();
    let (status, scheduled_count, detail) = match runtime.expiry_schedule.last_outcome() {
        Some(outcome) => (outcome.status, outcome.scheduled_count, outcome.detail),
        None if expected_count == 0 => (
            ExpiryScheduleStatus::Cleared,
            0,
            "No upcoming zkAPI deposit expiry reminders are scheduled.".to_string(),
        ),
        None if cfg!(windows) => (
            ExpiryScheduleStatus::Unverified,
            0,
            "Cloak is syncing expiry reminders with Windows notifications.".to_string(),
        ),
        None => (
            ExpiryScheduleStatus::Unverified,
            0,
            "Windows scheduled expiry alerts run on Windows.".to_string(),
        ),
    };
    let (venice_expiry, venice_outcome) = runtime.expiry_schedule.venice_key_state();
    let venice_key_expiry = venice_expiry.and_then(|secs| {
        let expires_at = DateTime::from_timestamp(i64::try_from(secs).ok()?, 0)?;
        let planned_key: Vec<ExpiryReminderDto> = venice_key_reminders(Some(secs), now())
            .into_iter()
            .filter_map(|item| {
                let fire_at = DateTime::from_timestamp(i64::try_from(item.at).ok()?, 0)?;
                Some(ExpiryReminderDto {
                    tag: item.tag,
                    fire_at,
                    title: item.title,
                })
            })
            .collect();
        let (v_status, v_detail) = match venice_outcome {
            Some(outcome) => (outcome.status, outcome.detail),
            None if planned_key.is_empty() => (
                ExpiryScheduleStatus::Cleared,
                "No upcoming Venice API key expiry reminders are scheduled.".to_string(),
            ),
            None => (
                ExpiryScheduleStatus::Unverified,
                "Windows scheduled expiry alerts run on Windows.".to_string(),
            ),
        };
        Some(VeniceKeyExpiryCareDto {
            expires_at,
            status: v_status,
            detail: v_detail,
            reminders: planned_key,
        })
    });
    ExpiryCareDto {
        status,
        scheduled_count,
        expected_count,
        detail,
        auto_withdraw_before_expiry: cfg.auto_withdraw_before_expiry,
        reminders: reminder_dtos,
        venice_key_expiry,
    }
}

/// Turns the automatic withdrawal 3 days before expiry on or off (`autoWithdrawBeforeExpiry`).
#[tauri::command]
pub async fn set_auto_withdraw_before_expiry(
    on: bool,
    app: AppHandle,
    runtime: State<'_, Arc<CloakRuntime>>,
) -> Result<AppStateSnapshot, AppError> {
    let updated_cfg = runtime.door_state.update_config(|cfg| {
        cfg.auto_withdraw_before_expiry = on;
    });
    runtime.save_config_and_sync(&updated_cfg)?;
    runtime.expiry_nudge.notify_one();
    let snapshot = runtime.snapshot();
    sync_tray_and_emit(&app, &snapshot);
    Ok(snapshot)
}

/// Starts the guard for this run of Cloak.
pub fn spawn_expiry_guard(runtime: Arc<CloakRuntime>) {
    tauri::async_runtime::spawn(async move {
        let mut guard = Guard::default();
        let mut every = tokio::time::interval(LOOK_EVERY);
        every.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = every.tick() => {}
                () = runtime.expiry_nudge.notified() => {}
            }
            guard.look(&runtime).await;
        }
    });
}

/// What the guard remembers in this run of Cloak.
#[derive(Default)]
struct Guard {
    /// The expiry whose reminders are on Windows' schedule.
    scheduled: Option<u64>,
    /// The expiry an automatic withdrawal approval was actually started for, so one deposit
    /// is never approved twice (`attemptedExpiry`), while transient fee/quote errors retry.
    attempted: Option<u64>,
    /// Deduplicates repeated non-terminal attention notices until the expiry, reason, or
    /// funding balance changes.
    last_notice_key: Option<(u64, u8, String)>,
    /// The paused notice was shown while the operator's pause lasts.
    told_paused: bool,
}

impl Guard {
    async fn notify_once(&mut self, expiry: u64, kind: u8, eth_balance: &str, notice: &Notice) {
        let key = (expiry, kind, eth_balance.to_string());
        if self.last_notice_key.as_ref() != Some(&key) {
            self.last_notice_key = Some(key);
            show_attention(notice).await;
        }
    }

    async fn look(&mut self, runtime: &CloakRuntime) {
        let cfg = runtime.door_state.config();
        let retry = runtime.expiry_schedule.take_retry_requested();
        if retry || self.scheduled != cfg.deposit_expires {
            self.scheduled = cfg.deposit_expires;
            let planned = reminders(cfg.deposit_expires, now());
            let outcome = schedule_reminders(&planned).await;
            runtime.expiry_schedule.record(outcome);
        }
        let Some(expiry) = withdrawal_due(&cfg, now(), self.attempted) else {
            self.told_paused = false;
            return;
        };
        let Ok(client) = funds::zkapi_client(runtime) else {
            return;
        };
        let Ok(wallet) = client.read_wallet().await else {
            return;
        };
        if let Err(err) = funds::keep_deposit_expiry(runtime, &wallet) {
            session_log::note("expiry", err.to_string());
        }
        let step = next_step(&wallet, chat_busy(runtime), expiry);
        if step == Step::Paused && !self.told_paused {
            show_attention(&Notice::Paused).await;
        }
        self.told_paused = step == Step::Paused;
        if step != Step::Withdraw {
            return;
        }
        let estimate = client.estimate_withdrawal_fee().await.ok();
        if !opted_in(&runtime.door_state.config(), expiry) || chat_busy(runtime) {
            return;
        }
        if let Some(notice) = fee_stop(estimate.as_ref()) {
            let kind = match notice {
                Notice::NeedsFee => 1,
                Notice::NotPrepared => 2,
                _ => 3,
            };
            self.notify_once(expiry, kind, &wallet.funding.eth_balance, &notice)
                .await;
            return;
        }
        let Ok(quote) = client.quote_withdrawal(&wallet).await else {
            self.notify_once(expiry, 4, &wallet.funding.eth_balance, &Notice::NotPrepared)
                .await;
            return;
        };
        if short_of_fee(&wallet, &quote) {
            self.notify_once(expiry, 5, &wallet.funding.eth_balance, &Notice::NeedsFee)
                .await;
            return;
        }
        // The key on this PC signs only while the person's switch is still on.
        if !opted_in(&runtime.door_state.config(), expiry) {
            return;
        }
        self.attempted = Some(expiry);
        match client.approve_withdrawal(&quote.id).await {
            Ok(status) if status.phase != "waiting_funds" => {}
            _ => show_attention(&Notice::Attention).await,
        }
    }
}

fn now() -> u64 {
    u64::try_from(Utc::now().timestamp()).unwrap_or(0)
}

/// A Chat turn is being answered (`queue.sending`).
fn chat_busy(runtime: &CloakRuntime) -> bool {
    runtime.chat_turns.lock().map_or(true, |turns| !turns.is_empty())
}

/// One reminder on Windows' schedule (`ExpiryReminder`).
#[derive(Serialize)]
struct Reminder {
    tag: &'static str,
    /// When it shows, in seconds since 1970.
    at: u64,
    title: &'static str,
    body: String,
}

/// The reminders still ahead at `now` for a deposit expiring at `expiry` (`reminders(for:now:)`).
fn reminders(expiry: Option<u64>, now: u64) -> Vec<Reminder> {
    let Some(expiry) = expiry.filter(|expiry| *expiry > now) else {
        return Vec::new();
    };
    let Some(date) = i64::try_from(expiry).ok().and_then(|at| DateTime::from_timestamp(at, 0))
    else {
        return Vec::new();
    };
    let date = date.with_timezone(&Local).format("%b %-d, %Y").to_string();
    MARKS
        .into_iter()
        .map(|(days, tag)| (days, tag, expiry.saturating_sub(days * DAY)))
        .filter(|(_, _, at)| *at > now)
        .map(|(days, tag, at)| {
            let (title, body) = reminder_words(days, &date);
            Reminder { tag, at, title, body }
        })
        .collect()
}

/// The words of the reminder `days` before a deposit expires on `date`.
fn reminder_words(days: u64, date: &str) -> (&'static str, String) {
    match days {
        10 => (
            "Deposit expiring",
            format!(
                "Your zkAPI deposit expires in 10 days. Withdraw your unspent ETH in Private \
                 Cloud before {date}."
            ),
        ),
        5 => (
            "Deposit expiring",
            format!(
                "Your zkAPI deposit expires in 5 days. Open Private Cloud and withdraw your \
                 deposit before {date}."
            ),
        ),
        2 => (
            "Action needed",
            "Your zkAPI deposit expires in 2 days. Withdraw now in Private Cloud so unspent ETH \
             isn't claimed after expiry."
                .to_string(),
        ),
        _ => (
            "Final reminder",
            format!(
                "Your zkAPI deposit expires in 24 hours. Withdraw your unspent ETH in Private \
                 Cloud before {date} so the operator can't claim it."
            ),
        ),
    }
}

/// The switch is on, `expiry` is still the deposit's, and the wallet may be used: wallet
/// terms accepted and a security profile that allows zkAPI, so never under Local PC only.
fn opted_in(cfg: &CloakConfig, expiry: u64) -> bool {
    cfg.auto_withdraw_before_expiry
        && cfg.deposit_expires == Some(expiry)
        && funds::ensure_zkapi_wallet(cfg).is_ok()
}

/// The expiry of the deposit whose automatic withdrawal is due at `now`: from 3 days before
/// it expires, once per deposit.
fn withdrawal_due(cfg: &CloakConfig, now: u64, attempted: Option<u64>) -> Option<u64> {
    let expiry = cfg.deposit_expires?;
    let due = now >= expiry.saturating_sub(AUTO_WITHDRAW_LEAD) && attempted != Some(expiry);
    (due && opted_in(cfg, expiry)).then_some(expiry)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Not now: the deposit is not ready and idle, or not active on the chain.
    Wait,
    /// The operator paused withdrawals.
    Paused,
    Withdraw,
}

/// What one read of the wallet allows, while `busy` says a Chat turn is being answered
/// (the Mac's checks of `payerState`, `isBusy` and `withdrawBlock`, in its order).
fn next_step(wallet: &ZkApiWallet, busy: bool, expiry: u64) -> Step {
    let note = wallet.view.wallet.note.as_ref().map(|note| note.expiry_ts);
    if wallet.state() != ZkApiState::Ready || note != Some(expiry) || busy {
        return Step::Wait;
    }
    let chain = wallet.view.chain.as_ref();
    if chain.is_some_and(|chain| chain.paused) {
        return Step::Paused;
    }
    let active =
        chain.is_none_or(|chain| chain.note.as_ref().is_some_and(|note| note.status == "active"));
    if active { Step::Withdraw } else { Step::Wait }
}

/// Why the gas estimate stops the withdrawal before it is quoted: no estimate, or the
/// wallet short of the gas it needs.
fn fee_stop(estimate: Option<&WithdrawalFeeEstimate>) -> Option<Notice> {
    let Some(estimate) = estimate else {
        return Some(Notice::NoFee);
    };
    match estimate.shortfall_wei.parse::<u128>() {
        Ok(shortfall) if shortfall > 0 => Some(Notice::Short(eth_up(shortfall))),
        _ => None,
    }
}

/// The funding wallet holds less ETH than the quote's gas fee (`confirmBlock`'s `needsFee`).
fn short_of_fee(wallet: &ZkApiWallet, quote: &PayQuote) -> bool {
    let balance =
        wallet.view.chain.as_ref().and_then(|chain| chain.balance_wei.parse::<u128>().ok());
    match (balance, quote.required_fee_wei.parse::<u128>()) {
        (Some(balance), Ok(fee)) => balance < fee,
        _ => false,
    }
}

/// `wei` in ETH, rounded up to 6 decimals.
fn eth_up(wei: u128) -> String {
    let micro = wei.div_ceil(1_000_000_000_000);
    let (whole, fraction) = (micro / 1_000_000, micro % 1_000_000);
    if fraction == 0 {
        format!("{whole} ETH")
    } else {
        format!("{whole}.{} ETH", format!("{fraction:06}").trim_end_matches('0'))
    }
}

/// Why the automatic withdrawal needs the person (`notifyAttention`).
#[derive(Debug, PartialEq, Eq)]
enum Notice {
    Paused,
    NoFee,
    /// Short of gas by this much ETH.
    Short(String),
    NotPrepared,
    NeedsFee,
    Attention,
}

impl Notice {
    fn words(&self) -> String {
        match self {
            Self::Paused => "zkAPI withdrawals are temporarily paused by the operator. Check \
                             Private Cloud before your deposit expires."
                .to_string(),
            Self::NoFee => "Cloak couldn't check Ethereum gas fees for automatic zkAPI \
                            withdrawal. Open Private Cloud to withdraw before expiry."
                .to_string(),
            Self::Short(eth) => format!(
                "Add at least {eth} more for Ethereum gas in Private Cloud, then withdraw your \
                 expiring zkAPI deposit."
            ),
            Self::NotPrepared => "Cloak couldn't prepare your automatic zkAPI withdrawal. Open \
                                  Private Cloud to withdraw before expiry."
                .to_string(),
            Self::NeedsFee => "Add a small amount of ETH for Ethereum gas in Private Cloud, \
                               then withdraw your expiring zkAPI deposit."
                .to_string(),
            Self::Attention => "Automatic zkAPI withdrawal needs your attention in Private \
                                Cloud before the 30-day limit."
                .to_string(),
        }
    }
}

/// The reminders still ahead at `now` for a Venice API key expiring at `expiration`
/// (`ExpiryGuard.veniceKeyReminders(for:now:)` — 7 days and 1 day before).
fn venice_key_reminders(expiration: Option<u64>, now: u64) -> Vec<Reminder> {
    let Some(expiration) = expiration.filter(|exp| *exp > now) else {
        return Vec::new();
    };
    let Some(date) = i64::try_from(expiration)
        .ok()
        .and_then(|at| DateTime::from_timestamp(at, 0))
    else {
        return Vec::new();
    };
    let date = date.with_timezone(&Local).format("%b %-d, %Y").to_string();
    VENICE_KEY_MARKS
        .into_iter()
        .map(|(days, tag)| (days, tag, expiration.saturating_sub(days * DAY)))
        .filter(|(_, _, at)| *at > now)
        .map(|(days, tag, at)| {
            let (title, body) = match days {
                7 => (
                    "Venice API key expires in 7 days",
                    format!(
                        "Rotate your Venice Inference key at venice.ai/settings/api and save it in \
                         Cloak Private Cloud before {date}."
                    ),
                ),
                _ => (
                    "Venice API key expires tomorrow",
                    format!(
                        "Replace your Venice Inference key in Cloak Private Cloud before {date} so \
                         DIEM daily credits keep working."
                    ),
                ),
            };
            Reminder {
                tag,
                at,
                title,
                body,
            }
        })
        .collect()
}

/// Puts `reminders` on Windows' schedule in place of the ones there, and verifies the result.
async fn schedule_reminders(reminders: &[Reminder]) -> ScheduleOutcome {
    schedule_reminders_in_group(ZKAPI_GROUP, reminders).await
}

async fn schedule_reminders_in_group(
    group: &'static str,
    reminders: &[Reminder],
) -> ScheduleOutcome {
    let input = json!({ "group": group, "reminders": reminders }).to_string();
    run_schedule_script(SCHEDULE_SCRIPT, &input, reminders.len()).await
}

/// Shows `notice` now, in place of the last one.
async fn show_attention(notice: &Notice) {
    let input = json!({ "title": ATTENTION_TITLE, "body": notice.words() }).to_string();
    run_notice_script(ATTENTION_SCRIPT, &input).await;
}

/// Removes the expiry reminders on Windows' schedule and schedules those in
/// `CLOAK_NOTICES`, verifying `$notifier.Setting` and the resulting scheduled count.
/// Prints `Cleared`, `Scheduled:<n>`, the Windows setting blocking alerts, or `Error: <reason>`.
#[cfg_attr(not(windows), allow(dead_code))]
const SCHEDULE_SCRIPT: &str = "\
$ErrorActionPreference = 'Stop'; \
try { \
  [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
  [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
  $notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('sh.regents.cloak'); \
  $data = ConvertFrom-Json $env:CLOAK_NOTICES; \
  $group = [string]$data.group; \
  if ([string]::IsNullOrWhiteSpace($group)) { $group = 'expiry' }; \
  foreach ($old in @($notifier.GetScheduledToastNotifications())) { \
    if ($null -ne $old -and $old.Group -eq $group) { $notifier.RemoveFromSchedule($old) } \
  }; \
  $items = @(); \
  if ($null -ne $data.reminders) { $items = @($data.reminders) }; \
  if ($items.Count -eq 0) { \
    'Cleared' \
  } else { \
    $setting = [string]$notifier.Setting; \
    if ($setting -in @('DisabledForApplication','DisabledForUser','DisabledByGroupPolicy','DisabledByManifest')) { \
      $setting \
    } else { \
      foreach ($r in $items) { \
        $xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
        $xml.LoadXml('<toast><visual><binding template=''ToastGeneric''><text></text><text></text></binding></visual></toast>'); \
        $texts = $xml.GetElementsByTagName('text'); \
        $texts.Item(0).AppendChild($xml.CreateTextNode([string]$r.title)) | Out-Null; \
        $texts.Item(1).AppendChild($xml.CreateTextNode([string]$r.body)) | Out-Null; \
        $at = [DateTimeOffset]::FromUnixTimeSeconds([long]$r.at); \
        $toast = [Windows.UI.Notifications.ScheduledToastNotification]::new($xml, $at); \
        $toast.Tag = [string]$r.tag; \
        $toast.Group = $group; \
        $notifier.AddToSchedule($toast) \
      }; \
      $count = 0; \
      foreach ($s in @($notifier.GetScheduledToastNotifications())) { \
        if ($null -ne $s -and $s.Group -eq $group) { $count++ } \
      }; \
      'Scheduled:' + [string]$count \
    } \
  } \
} catch { \
  'Error: ' + $_.Exception.Message \
}";

/// Shows the notice in `CLOAK_NOTICES` now, replacing the last one shown. Prints `Done`,
/// or `Error: ` and the reason.
#[cfg_attr(not(windows), allow(dead_code))]
const ATTENTION_SCRIPT: &str = "\
$ErrorActionPreference = 'Stop'; \
try { \
  [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
  [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
  $notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('sh.regents.cloak'); \
  $data = ConvertFrom-Json $env:CLOAK_NOTICES; \
  $xml = New-Object Windows.Data.Xml.Dom.XmlDocument; \
  $xml.LoadXml('<toast><visual><binding template=''ToastGeneric''><text></text><text></text></binding></visual></toast>'); \
  $texts = $xml.GetElementsByTagName('text'); \
  $texts.Item(0).AppendChild($xml.CreateTextNode([string]$data.title)) | Out-Null; \
  $texts.Item(1).AppendChild($xml.CreateTextNode([string]$data.body)) | Out-Null; \
  $toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
  $toast.Tag = 'autowithdraw'; \
  $toast.Group = 'expiry'; \
  $notifier.Show($toast); \
  'Done' \
} catch { \
  'Error: ' + $_.Exception.Message \
}";

#[cfg_attr(not(windows), allow(dead_code))]
fn parse_schedule_outcome(answer: &str, expected: usize) -> ScheduleOutcome {
    let refused = |detail: &str| ScheduleOutcome {
        status: ExpiryScheduleStatus::Refused,
        scheduled_count: 0,
        expected_count: expected,
        detail: detail.to_string(),
    };
    let failed = |scheduled_count: usize, detail: String| ScheduleOutcome {
        status: ExpiryScheduleStatus::Failed,
        scheduled_count,
        expected_count: expected,
        detail,
    };
    if answer == "Cleared" && expected == 0 {
        return ScheduleOutcome {
            status: ExpiryScheduleStatus::Cleared,
            scheduled_count: 0,
            expected_count: 0,
            detail: "No upcoming zkAPI deposit expiry reminders are scheduled.".to_string(),
        };
    }
    if let Some(raw_count) = answer.strip_prefix("Scheduled:")
        && let Ok(count) = raw_count.trim().parse::<usize>()
    {
        if expected > 0 && count >= expected {
            return ScheduleOutcome {
                status: ExpiryScheduleStatus::Scheduled,
                scheduled_count: count,
                expected_count: expected,
                detail: format!(
                    "Windows verified {count} of {expected} scheduled expiry reminders (delivered even when Cloak is closed)."
                ),
            };
        }
        return failed(
            count,
            format!(
                "Windows kept {count} of {expected} expiry reminders. Check Windows notification settings and try Test Alert."
            ),
        );
    }
    match answer {
        "DisabledForApplication" => refused("Alerts from Cloak are off in Windows Settings."),
        "DisabledForUser" => refused("Alerts are off for this Windows account."),
        "DisabledByGroupPolicy" => refused("Your organization turned off alerts on this PC."),
        "DisabledByManifest" => refused("Windows doesn't allow alerts from this copy of Cloak."),
        other => match other.strip_prefix("Error: ") {
            Some(reason) => failed(
                0,
                format!("Windows didn't schedule expiry reminders: {reason}"),
            ),
            None => failed(
                0,
                "Windows gave no clear answer when scheduling expiry reminders.".to_string(),
            ),
        },
    }
}

#[cfg(windows)]
async fn run_schedule_script(
    script: &'static str,
    input: &str,
    expected: usize,
) -> ScheduleOutcome {
    let input = Some(("CLOAK_NOTICES", std::ffi::OsStr::new(input)));
    match crate::trust_proofs::run_powershell(script, input).await {
        Ok(answer) => {
            let outcome = parse_schedule_outcome(&answer, expected);
            if matches!(
                outcome.status,
                ExpiryScheduleStatus::Refused | ExpiryScheduleStatus::Failed
            ) {
                session_log::note("expiry", outcome.detail.as_str());
            }
            outcome
        }
        Err(reason) => {
            session_log::note("expiry", reason.as_str());
            ScheduleOutcome {
                status: ExpiryScheduleStatus::Failed,
                scheduled_count: 0,
                expected_count: expected,
                detail: reason,
            }
        }
    }
}

#[cfg(not(windows))]
async fn run_schedule_script(
    _script: &'static str,
    _input: &str,
    expected: usize,
) -> ScheduleOutcome {
    if expected == 0 {
        ScheduleOutcome {
            status: ExpiryScheduleStatus::Cleared,
            scheduled_count: 0,
            expected_count: 0,
            detail: "No upcoming zkAPI deposit expiry reminders are scheduled.".to_string(),
        }
    } else {
        ScheduleOutcome {
            status: ExpiryScheduleStatus::Unverified,
            scheduled_count: 0,
            expected_count: expected,
            detail: "Windows scheduled expiry alerts run on Windows.".to_string(),
        }
    }
}

#[cfg(windows)]
async fn run_notice_script(script: &'static str, input: &str) {
    let input = Some(("CLOAK_NOTICES", std::ffi::OsStr::new(input)));
    match crate::trust_proofs::run_powershell(script, input).await {
        Ok(answer) if answer == "Done" => {}
        Ok(answer) | Err(answer) => session_log::note("expiry", answer),
    }
}

#[cfg(not(windows))]
async fn run_notice_script(_script: &'static str, _input: &str) {}

#[cfg(test)]
mod tests {
    use cloak_core::{CURRENT_WALLET_TERMS_VERSION, SecurityProfile};

    use super::*;

    const EXPIRY: u64 = 1_800_000_000;

    fn opted_in_cfg() -> CloakConfig {
        let mut cfg = CloakConfig::default();
        cfg.set_security_profile(SecurityProfile::PrivateCloud);
        cfg.wallet_terms_version = CURRENT_WALLET_TERMS_VERSION;
        cfg.auto_withdraw_before_expiry = true;
        cfg.deposit_expires = Some(EXPIRY);
        cfg
    }

    fn wallet(view: serde_json::Value, withdrawal_phase: &str) -> ZkApiWallet {
        ZkApiWallet {
            view: serde_json::from_value(view).unwrap(),
            funding: serde_json::from_value(json!({
                "address": "0x1111111111111111111111111111111111111111",
                "chain_id": 1,
                "eth_balance": "0",
                "phase": "active"
            }))
            .unwrap(),
            withdrawal: serde_json::from_value(json!({
                "eth_balance": "0",
                "private_balance": 1_000_000,
                "note_id": 7,
                "phase": withdrawal_phase
            }))
            .unwrap(),
            returning: serde_json::from_value(json!({ "eth_balance": "0", "phase": "ready" }))
                .unwrap(),
        }
    }

    fn view(pending: bool, chain: serde_json::Value) -> serde_json::Value {
        json!({
            "wallet": {
                "has_note": true,
                "pending_request": pending,
                "note": { "note_id": 7, "expiry_ts": EXPIRY }
            },
            "chain": chain
        })
    }

    fn chain(paused: bool, status: &str) -> serde_json::Value {
        json!({
            "block": 1,
            "time": 1,
            "paused": paused,
            "balance_wei": "5000",
            "note": { "status": status, "expiry_ts": EXPIRY }
        })
    }

    fn ready() -> ZkApiWallet {
        wallet(view(false, chain(false, "active")), "ready")
    }

    fn estimate(shortfall_wei: &str) -> WithdrawalFeeEstimate {
        WithdrawalFeeEstimate {
            balance_wei: "5000".to_string(),
            gas_limit: 21_000,
            expected_fee_wei: "1000".to_string(),
            required_fee_wei: "2000".to_string(),
            fee_reserve_wei: "1000".to_string(),
            shortfall_wei: shortfall_wei.to_string(),
        }
    }

    fn quote(required_fee_wei: &str) -> PayQuote {
        serde_json::from_value(json!({
            "id": "q1",
            "kind": "withdrawal",
            "amount": 1_000_000,
            "principal_wei": "1000000000000000",
            "required_fee_wei": required_fee_wei,
            "required_total_wei": required_fee_wei,
            "shortfall_wei": "0",
            "expires_at": 0
        }))
        .unwrap()
    }

    fn marks(expiry: Option<u64>, now: u64) -> Vec<(&'static str, u64)> {
        reminders(expiry, now).into_iter().map(|r| (r.tag, r.at)).collect()
    }

    #[test]
    fn reminders_come_10_5_2_and_1_days_before_expiry_and_only_while_ahead() {
        assert_eq!(
            marks(Some(EXPIRY), EXPIRY - 30 * DAY),
            vec![
                ("10d", EXPIRY - 10 * DAY),
                ("5d", EXPIRY - 5 * DAY),
                ("2d", EXPIRY - 2 * DAY),
                ("1d", EXPIRY - DAY),
            ]
        );
        assert_eq!(
            marks(Some(EXPIRY), EXPIRY - 4 * DAY),
            vec![("2d", EXPIRY - 2 * DAY), ("1d", EXPIRY - DAY)]
        );
        // A mark whose moment has come is not scheduled again, so each shows once.
        assert_eq!(marks(Some(EXPIRY), EXPIRY - 2 * DAY), vec![("1d", EXPIRY - DAY)]);
        assert!(marks(Some(EXPIRY), EXPIRY - DAY).is_empty());
        assert!(marks(Some(EXPIRY), EXPIRY + 1).is_empty());
        assert!(marks(None, EXPIRY - 30 * DAY).is_empty());
    }

    #[test]
    fn the_withdrawal_is_due_from_exactly_3_days_before_expiry() {
        let cfg = opted_in_cfg();
        let at = EXPIRY - 3 * DAY;
        assert_eq!(withdrawal_due(&cfg, at - 1, None), None);
        assert_eq!(withdrawal_due(&cfg, at, None), Some(EXPIRY));
        assert_eq!(withdrawal_due(&cfg, EXPIRY + DAY, None), Some(EXPIRY));

        let mut none = opted_in_cfg();
        none.deposit_expires = None;
        assert_eq!(withdrawal_due(&none, at, None), None);
    }

    #[test]
    fn the_withdrawal_never_runs_with_the_switch_off_under_local_only_or_without_wallet_terms() {
        let at = EXPIRY - 3 * DAY;

        let mut off = opted_in_cfg();
        off.auto_withdraw_before_expiry = false;
        assert_eq!(withdrawal_due(&off, at, None), None);

        let mut local = opted_in_cfg();
        local.set_security_profile(SecurityProfile::LocalOnly);
        assert_eq!(withdrawal_due(&local, at, None), None);

        let mut unsigned = opted_in_cfg();
        unsigned.wallet_terms_version = 0;
        assert_eq!(withdrawal_due(&unsigned, at, None), None);

        let mut anon = opted_in_cfg();
        anon.set_security_profile(SecurityProfile::AnonCloud);
        assert_eq!(withdrawal_due(&anon, at, None), Some(EXPIRY));
    }

    #[test]
    fn one_deposit_is_withdrawn_automatically_at_most_once() {
        let cfg = opted_in_cfg();
        let at = EXPIRY - 3 * DAY;
        assert_eq!(withdrawal_due(&cfg, at, Some(EXPIRY)), None);
        assert_eq!(withdrawal_due(&cfg, EXPIRY + DAY, Some(EXPIRY)), None);
        // A later deposit has its own expiry and its own one try.
        assert_eq!(withdrawal_due(&cfg, at, Some(EXPIRY - 30 * DAY)), Some(EXPIRY));
        // The key signs only while the switch and the expiry it was due for still hold.
        assert!(opted_in(&cfg, EXPIRY));
        assert!(!opted_in(&cfg, EXPIRY + DAY));
        let mut off = opted_in_cfg();
        off.auto_withdraw_before_expiry = false;
        assert!(!opted_in(&off, EXPIRY));
    }

    #[test]
    fn the_withdrawal_waits_for_an_idle_ready_deposit_active_on_the_chain() {
        assert_eq!(next_step(&ready(), false, EXPIRY), Step::Withdraw);
        assert_eq!(next_step(&ready(), true, EXPIRY), Step::Wait);
        assert_eq!(next_step(&ready(), false, EXPIRY + DAY), Step::Wait);
        assert_eq!(
            next_step(&wallet(view(true, chain(false, "active")), "ready"), false, EXPIRY),
            Step::Wait
        );
        assert_eq!(
            next_step(&wallet(view(false, chain(false, "active")), "quoted"), false, EXPIRY),
            Step::Wait
        );
        assert_eq!(
            next_step(&wallet(view(false, chain(true, "active")), "ready"), false, EXPIRY),
            Step::Paused
        );
        assert_eq!(
            next_step(
                &wallet(view(false, chain(false, "pending_withdrawal")), "ready"),
                false,
                EXPIRY
            ),
            Step::Wait
        );
        assert_eq!(
            next_step(&wallet(view(false, serde_json::Value::Null), "ready"), false, EXPIRY),
            Step::Withdraw
        );
    }

    #[test]
    fn the_gas_checks_stop_the_withdrawal_before_it_is_quoted_or_signed() {
        assert_eq!(fee_stop(None), Some(Notice::NoFee));
        assert_eq!(fee_stop(Some(&estimate("0"))), None);
        assert!(matches!(fee_stop(Some(&estimate("1"))), Some(Notice::Short(_))));

        assert!(short_of_fee(&ready(), &quote("5001")));
        assert!(!short_of_fee(&ready(), &quote("5000")));
        assert!(!short_of_fee(&wallet(view(false, serde_json::Value::Null), "ready"), &quote("1")));
    }

    #[test]
    fn a_gas_shortfall_is_rounded_up_to_a_millionth_of_an_eth() {
        assert_eq!(eth_up(1), "0.000001 ETH");
        assert_eq!(eth_up(1_500_000_000_000_000), "0.0015 ETH");
        assert_eq!(eth_up(1_500_000_000_000_001), "0.001501 ETH");
        assert_eq!(eth_up(2_000_000_000_000_000_000), "2 ETH");
    }

    #[test]
    fn schedule_answers_verify_count_and_report_windows_refusals() {
        let ok = parse_schedule_outcome("Scheduled:4", 4);
        assert_eq!(ok.status, ExpiryScheduleStatus::Scheduled);
        assert_eq!((ok.scheduled_count, ok.expected_count), (4, 4));

        let partial = parse_schedule_outcome("Scheduled:2", 4);
        assert_eq!(partial.status, ExpiryScheduleStatus::Failed);
        assert_eq!((partial.scheduled_count, partial.expected_count), (2, 4));

        let cleared = parse_schedule_outcome("Cleared", 0);
        assert_eq!(cleared.status, ExpiryScheduleStatus::Cleared);

        for setting in [
            "DisabledForApplication",
            "DisabledForUser",
            "DisabledByGroupPolicy",
            "DisabledByManifest",
        ] {
            let refused = parse_schedule_outcome(setting, 4);
            assert_eq!(refused.status, ExpiryScheduleStatus::Refused, "{setting}");
            assert_eq!(refused.scheduled_count, 0);
        }

        let err = parse_schedule_outcome("Error: Access denied.", 4);
        assert_eq!(err.status, ExpiryScheduleStatus::Failed);
        assert!(err.detail.contains("Access denied."));

        let tracker = ExpiryScheduleTracker::default();
        tracker.record(err);
        assert!(!tracker.take_retry_requested());
        tracker.request_retry();
        assert!(tracker.take_retry_requested());
        assert!(!tracker.take_retry_requested());
    }

    #[test]
    fn venice_key_reminders_schedule_7d_and_1d_ahead_and_parse_iso_dates() {
        let marks: Vec<(&'static str, u64)> = venice_key_reminders(Some(EXPIRY), EXPIRY - 14 * DAY)
            .into_iter()
            .map(|r| (r.tag, r.at))
            .collect();
        assert_eq!(marks, vec![("7d", EXPIRY - 7 * DAY), ("1d", EXPIRY - DAY)]);

        let near: Vec<&'static str> = venice_key_reminders(Some(EXPIRY), EXPIRY - 3 * DAY)
            .into_iter()
            .map(|r| r.tag)
            .collect();
        assert_eq!(near, vec!["1d"]);

        assert!(venice_key_reminders(Some(EXPIRY), EXPIRY - DAY).is_empty());
        assert!(venice_key_reminders(None, EXPIRY - 14 * DAY).is_empty());

        assert!(parse_iso_expiry_secs(Some("2027-01-15T00:00:00Z")).is_some());
        assert!(parse_iso_expiry_secs(Some("2027-01-15T00:00:00.000Z")).is_some());
        assert!(parse_iso_expiry_secs(Some("2027-01-15")).is_some());
        assert_eq!(parse_iso_expiry_secs(Some("")), None);
        assert_eq!(parse_iso_expiry_secs(Some("not-a-date")), None);
        assert_eq!(parse_iso_expiry_secs(None), None);
    }

    #[tokio::test]
    async fn transient_fee_or_quote_failure_does_not_burn_attempt_and_deduplicates_notices() {
        let mut guard = Guard::default();
        let cfg = opted_in_cfg();
        let at = EXPIRY - 3 * DAY;

        // First transient failure notifies once and leaves `attempted == None` so retries happen.
        guard
            .notify_once(EXPIRY, 1, "0.0001", &Notice::NeedsFee)
            .await;
        assert_eq!(guard.attempted, None);
        assert_eq!(
            guard.last_notice_key,
            Some((EXPIRY, 1, "0.0001".to_string()))
        );
        assert_eq!(withdrawal_due(&cfg, at, guard.attempted), Some(EXPIRY));

        // Same balance/reason stays deduplicated; topping up balance updates the notice key.
        guard
            .notify_once(EXPIRY, 1, "0.0001", &Notice::NeedsFee)
            .await;
        assert_eq!(
            guard.last_notice_key,
            Some((EXPIRY, 1, "0.0001".to_string()))
        );
        guard
            .notify_once(EXPIRY, 4, "0.005", &Notice::NotPrepared)
            .await;
        assert_eq!(
            guard.last_notice_key,
            Some((EXPIRY, 4, "0.005".to_string()))
        );
        assert_eq!(guard.attempted, None);
        assert_eq!(withdrawal_due(&cfg, at, guard.attempted), Some(EXPIRY));
    }
}
