//! Malibu-inspired Antseed Serving Cockpit (`Work -> Antseed`) and `Work -> Overview`
//! 28-day Serving Fleet & Activity/Utilization Heatmap.
//!
//! # Lifecycle & Security Invariants
//! 1. All disk reads (`read_antseed_colony_ledger_readonly`, `read_work_activity_heatmap_readonly`)
//!    are strictly side-effect free and symlink-checked.
//! 2. Every async load and buyer probe carries a monotonic generation token + `AbortSlot`
//!    (`WorkAsyncSlot`) verified through `work_guard` before any UI state write or notice.
//! 3. Durable settlement accounting (`AntseedDurableSettlement`) is strictly separated from
//!    clearable UI receipts and never leaks into Plane-A MCP reads.
//! 4. Explicit `is_visible` pause/resume cancels background refreshes when hidden; `LocalOnly`,
//!    `OfflineSession`, and `Lock` unconditionally tear down live probes and wipe sensitive
//!    settlement/activity snapshots on lock.

use super::darkbloom::is_apple_silicon_host;
use super::pick;
use super::schema::{LiveLoadState, WorkTabId};
use super::shell::app_shell::{WorkAsyncSlot, spawn_blocking_guarded};
use super::state::{
    AntseedHealthReadout, AntseedProjectNav, AntseedSubTab, Cx, WorkWorkbenchView, antseed_activity,
};
use crate::state::AppSession;
use cloak_core::antseed_mcp::{
    ANTSEED_MCP_PROPOSE_TOOLS, ANTSEED_MCP_READ_TOOLS, AntseedColonyLedgerFile,
    AntseedColonySessionRecord, AntseedVerifierStatus, WorkActivityHeatmapSnapshot, WorkHeatmapDay,
    parse_verifier_mismatch_error, read_antseed_colony_ledger_readonly,
    read_work_activity_heatmap_readonly,
};
use cloak_core::colony_e2e::ColonyPlan;
use cloak_core::colony_transport::AntseedTryAskOutcome;
use cloak_desktop_service::{
    AntseedActionOutcome, AntseedActionRequest, AntseedDesktopWalletSnapshot, AntseedRuntimeStatus,
};
use cloak_platform::chrome::{AppsSubRoute, CloakDestination, PrivateFundsSubRoute, WorkSubRoute};
use cloak_ui_kit::Btn::{self, Ghost, Primary};
use cloak_ui_kit::NoticeTone::{self, ErrorRed, InfoBlue, LiveGreen, Neutral, SecurityOrange};
use cloak_ui_kit::{
    ActionBar, BreakUiMode, ConfirmSheet, CopySecretButton, FormPageBuilder, Format, MetricItem,
    MetricStrip, PageHeader, PostureBanner, Row, SectionTabs, StatusPill, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

pub(crate) const ANTSEED_LOOPBACK_V1: &str = "http://127.0.0.1:8377/v1";
const OVERVIEW_HEATMAP_DAYS: usize = 28;
const COCKPIT_TTL: Duration = Duration::from_secs(8);

/// Distinct buyer probe states keeping verifier conflicts and seller rejections separate
/// from an offline local buyer (`d5393e485`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AntseedBuyerProbeOutcome {
    Ready {
        model_count: usize,
        model_ids: Vec<String>,
    },
    VerifierMismatch {
        pinned: Option<String>,
        installed: Option<String>,
        detail: String,
    },
    VerificationFailed {
        detail: String,
    },
    Offline {
        reason: String,
    },
}

#[derive(Default)]
pub(crate) struct AntseedCockpitState {
    pub ledger_slot: WorkAsyncSlot,
    pub ledger: LiveLoadState<AntseedColonyLedgerFile>,
    pub ledger_checked_at: Option<Instant>,
    pub heatmap_slot: WorkAsyncSlot,
    pub heatmap: LiveLoadState<WorkActivityHeatmapSnapshot>,
    pub heatmap_checked_at: Option<Instant>,
    pub buyer_probe: LiveLoadState<AntseedBuyerProbeOutcome>,
    pub runtime_slot: WorkAsyncSlot,
    pub runtime: LiveLoadState<AntseedRuntimeStatus>,
    pub runtime_checked_at: Option<Instant>,
    pub wallet_slot: WorkAsyncSlot,
    pub wallet: LiveLoadState<AntseedDesktopWalletSnapshot>,
    pub action_slot: WorkAsyncSlot,
    pub action_note: Option<(bool, String)>,
    pub last_payout_code: Option<String>,
    pub try_ask_slot: WorkAsyncSlot,
    pub try_ask_outcome: Option<AntseedTryAskOutcome>,
    pub try_prompt_input: Option<Entity<InputState>>,
    pub colony_join_input: Option<Entity<InputState>>,
    pub payout_wallet_input: Option<Entity<InputState>>,
    pub ants_amount_input: Option<Entity<InputState>>,
}

impl AntseedCockpitState {
    pub(crate) fn cancel_in_flight(&mut self) {
        for s in [
            &mut self.ledger_slot,
            &mut self.heatmap_slot,
            &mut self.runtime_slot,
            &mut self.wallet_slot,
            &mut self.action_slot,
            &mut self.try_ask_slot,
        ] {
            s.cancel();
        }
    }

    pub(crate) fn on_posture_down(&mut self, locked: bool) {
        self.cancel_in_flight();
        self.buyer_probe = LiveLoadState::NotLoaded;
        (self.try_ask_outcome, self.action_note) = (None, None);
        if locked {
            self.ledger = LiveLoadState::NotLoaded;
            self.heatmap = LiveLoadState::NotLoaded;
            self.runtime = LiveLoadState::NotLoaded;
            self.wallet = LiveLoadState::NotLoaded;
            (
                self.ledger_checked_at,
                self.heatmap_checked_at,
                self.runtime_checked_at,
            ) = (None, None, None);
            self.last_payout_code = None;
        }
    }
}

pub(crate) fn classify_antseed_buyer_http_error(
    status: u16,
    body: &[u8],
) -> AntseedBuyerProbeOutcome {
    let b = &body[..body.len().min(4096)];
    let detail = serde_json::from_slice::<Value>(b)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| String::from_utf8_lossy(b).into_owned());
    let clean = detail.trim();
    if matches!(status, 500 | 502 | 503) {
        if let Some((pinned, installed)) = parse_verifier_mismatch_error(clean) {
            let detail = match &installed {
                Some(i) => format!(
                    "Verifier version conflict: {i} installed, {pinned} required by @antseed/cli."
                ),
                None => format!(
                    "Pinned verifier @antseed/antseed-verifier@{pinned} is not prepared yet."
                ),
            };
            return AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned: Some(pinned),
                installed,
                detail,
            };
        }
        if clean.contains("@antseed/antseed-verifier") && clean.contains("version-locked") {
            return AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned: None,
                installed: None,
                detail: "Antseed’s pinned verifier version changed. Prepare it and restart buyer."
                    .into(),
            };
        }
        if clean.contains("failed required verification") {
            return AntseedBuyerProbeOutcome::VerificationFailed {
                detail: "Antseed couldn’t verify the selected seller.".into(),
            };
        }
    }
    AntseedBuyerProbeOutcome::Offline {
        reason: "Buyer unreachable. Start the local buyer and try again.".into(),
    }
}

pub(crate) async fn probe_antseed_buyer_http() -> AntseedBuyerProbeOutcome {
    let off = |r: &str| AntseedBuyerProbeOutcome::Offline { reason: r.into() };
    let unreach = || off("Buyer unreachable. Start the local buyer and try again.");
    let Ok(cli) = cloak_core::build_strict_loopback_client(
        Some(Duration::from_secs(2)),
        Duration::from_secs(5),
    ) else {
        return unreach();
    };
    let Ok(mut resp) = cli
        .get(format!("{ANTSEED_LOOPBACK_V1}/models"))
        .send()
        .await
    else {
        return unreach();
    };
    let (st, ok) = (resp.status().as_u16(), resp.status().is_success());
    let lim = pick(ok, 2 * 1024 * 1024, 4096);
    if resp.content_length().is_some_and(|n| n > lim as u64) {
        return unreach();
    }
    let mut bytes = Vec::new();
    while let Ok(Some(ch)) = resp.chunk().await {
        if bytes.len().saturating_add(ch.len()) > lim {
            break;
        }
        bytes.extend_from_slice(&ch);
    }
    if !ok {
        return classify_antseed_buyer_http_error(st, &bytes);
    }
    let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
        return off("Unreadable response from local buyer. Check status and retry.");
    };
    if let Some(m) = body
        .pointer("/error/message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        && m.contains("@antseed/antseed-verifier")
        && m.contains("version-locked")
    {
        return classify_antseed_buyer_http_error(502, &bytes);
    }
    let Some(ms) = [&body["data"], &body["models"], &body]
        .into_iter()
        .find_map(Value::as_array)
    else {
        return off("No buyer model list. Check the buyer and retry.");
    };
    let model_ids = ms
        .iter()
        .take(6)
        .filter_map(|m| {
            m.get("id")
                .or_else(|| m.get("model"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .collect();
    AntseedBuyerProbeOutcome::Ready {
        model_count: ms.len(),
        model_ids,
    }
}

pub(crate) fn verifier_cockpit_summary(
    v: Option<&AntseedVerifierStatus>,
    req: bool,
) -> (&'static str, String) {
    let pin = v
        .and_then(|x| x.pinned_version.as_deref())
        .unwrap_or("pinned");
    match v.map(|x| x.status.as_str()) {
        Some("aligned") => ("Prepared", format!("Pinned verifier v{pin} installed")),
        Some("drifted") => (
            "Drift",
            format!(
                "{} installed · {} pinned",
                v.and_then(|x| x.installed_version.as_deref())
                    .unwrap_or("?"),
                v.and_then(|x| x.pinned_version.as_deref()).unwrap_or("?")
            ),
        ),
        Some("missing") if req => ("Required", format!("Prepare v{pin} before starting")),
        Some("missing") => ("Not installed", format!("v{pin} available on demand")),
        Some("unsafe_path") => (
            "Unsafe path",
            "Remove symlinks in ~/.antseed/plugins".into(),
        ),
        _ => (
            "Standby",
            "Built-in Colony needs no CLI; verifier checks buyer peers".into(),
        ),
    }
}

pub(crate) fn serving_posture_summary(
    hro: &AntseedHealthReadout,
    net: bool,
    locked: bool,
) -> (&'static str, String) {
    if locked {
        return ("Locked", "Unlock Cloak to inspect live serving".into());
    }
    if !net {
        return ("Paused", "Blocked by Settings privacy posture".into());
    }
    let h = &hro.health;
    let fail =
        h.buyer_state == "failed" || h.seller_state == "failed" || h.colony_phase == "failed";
    let state = match antseed_activity(h) {
        (true, true, _) => "Serving + Buyer",
        (true, false, _) => "Serving (E2EE)",
        (false, true, true) => "Buyer + Seller",
        (false, true, false) => "Buyer Active",
        (false, false, true) => "Seller Active",
        _ if h.colony_phase == "paused" => "Paused",
        _ if fail => "Faulted",
        _ if h.colony_plan_ready && h.local_model_count > 0 => "Prepared",
        _ => "Stopped",
    };
    (
        state,
        format!(
            "Colony: {} · Buyer: {} · Seller: {}",
            h.colony_phase, h.buyer_state, h.seller_state
        ),
    )
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
fn preview_colony_ledger(_: BreakUiMode) -> Option<AntseedColonyLedgerFile> {
    None
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
fn preview_colony_ledger(mode: BreakUiMode) -> Option<AntseedColonyLedgerFile> {
    if matches!(mode, BreakUiMode::Normal | BreakUiMode::Empty) {
        return None;
    }
    let svc = pick(
        mode == BreakUiMode::WorstCase,
        "qwen3.5-27b-very-long-colony-service-identifier-0123456789",
        "qwen3.5-9b",
    );
    let raw = format!(
        concat!(
            r#"{{"schemaVersion":1,"ledgerPresent":true,"settlement":{{"settledClaimableMicroUsd":14820000,"#,
            r#""pendingChannelMicroUsd":1950000,"poolEstTodayMicroUsd":3400000,"poolEst7dMicroUsd":18250000,"#,
            r#""poolEstTotalMicroUsd":62100000,"chainId":8453,"poolContractVerified":true,"#,
            r#""linkedPayoutWallet":"0x42a9000000000000000000000000000000007e3b","#,
            r#""workerAddress":"0x91c0000000000000000000000000000000002f10","lastReportAt":"2026-12-20T18:00:00Z"}},"#,
            r#""sessions":[{{"service":"{0}","poolLabel":"Base Colony Pool (Verified)","modelId":"Qwen3.5-9B-4bit","#,
            r#""engine":"mlx-serve","phase":"sharing","e2eeActive":true,"meteredRequests":148,"freeRequests":19,"#,
            r#""healthChecks":42,"workerShareBps":8500,"memoryLeaseBytes":10737418240,"updatedAt":"2026-12-20T17:58:00Z"}}],"#,
            r#""daily":[{{"dateUtc":"2026-12-20","requestsServed":167,"servingMinutes":310,"settledMicroUsd":3400000}}]}}"#
        ),
        svc
    );
    serde_json::from_str(&raw).ok()
}

fn heatmap_from_counts(pat: [u32; OVERVIEW_HEATMAP_DAYS]) -> WorkActivityHeatmapSnapshot {
    let today = chrono::Utc::now().date_naive();
    let max_d = pat.iter().copied().max().unwrap_or(0);
    let mut snap = WorkActivityHeatmapSnapshot {
        days: Vec::with_capacity(OVERVIEW_HEATMAP_DAYS),
        max_day_events: max_d,
        ..Default::default()
    };
    for (i, total) in pat.into_iter().enumerate() {
        let date_utc = (today - chrono::Duration::days((OVERVIEW_HEATMAP_DAYS - 1 - i) as i64))
            .format("%Y-%m-%d")
            .to_string();
        let (antseed_colony, other_work) = ((total * 3) / 4, total - (total * 3) / 4);
        let level = if total == 0 {
            0
        } else if max_d <= 1 {
            4
        } else {
            1 + (((total - 1) * 3) / (max_d - 1)).min(3) as u8
        };
        snap.active_days += usize::from(total > 0);
        snap.total_events += total;
        snap.antseed_colony_events += antseed_colony;
        snap.other_work_events += other_work;
        snap.days.push(WorkHeatmapDay {
            date_utc,
            antseed_colony,
            other_work,
            total,
            level,
        });
    }
    snap
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
fn preview_overview_heatmap(_: BreakUiMode) -> Option<WorkActivityHeatmapSnapshot> {
    None
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
fn preview_overview_heatmap(mode: BreakUiMode) -> Option<WorkActivityHeatmapSnapshot> {
    if mode == BreakUiMode::Normal {
        return None;
    }
    let pat = match mode {
        BreakUiMode::Empty => [0; OVERVIEW_HEATMAP_DAYS],
        BreakUiMode::One => {
            let mut p = [0; OVERVIEW_HEATMAP_DAYS];
            p[OVERVIEW_HEATMAP_DAYS - 1] = 4;
            p
        }
        _ => [
            0, 2, 4, 1, 6, 8, 3, 0, 5, 9, 12, 7, 4, 2, 1, 6, 11, 15, 9, 5, 3, 2, 8, 14, 18, 12, 9,
            16,
        ],
    };
    Some(heatmap_from_counts(pat))
}

fn empty_heatmap_28() -> WorkActivityHeatmapSnapshot {
    heatmap_from_counts([0; OVERVIEW_HEATMAP_DAYS])
}

fn cell_bg(lvl: u8, dark: bool, cx: &App) -> Hsla {
    if lvl == 0 {
        return cx.theme().background;
    }
    let a = match (lvl, dark) {
        (1, true) => 0.28,
        (1, false) => 0.22,
        (2, true) => 0.50,
        (2, false) => 0.44,
        (3, true) => 0.75,
        (3, false) => 0.70,
        _ => 1.0,
    };
    Hsla::from(rgb(LiveGreen.border_hex(dark))).opacity(a)
}

fn day_tip(d: &WorkHeatmapDay) -> String {
    if d.total == 0 {
        format!("{} · No recorded activity", d.date_utc)
    } else {
        format!(
            "{} · {} (Colony: {} · Work ops: {})",
            d.date_utc,
            Format::plural(d.total as usize, "event", "events"),
            d.antseed_colony,
            d.other_work
        )
    }
}

fn non_empty<'a>(s: &'a str, fb: &'static str) -> &'a str {
    let t = s.trim();
    if t.is_empty() { fb } else { t }
}

fn read_inp(inp: &Option<Entity<InputState>>, cx: &App) -> String {
    inp.as_ref()
        .map(|e| e.read(cx).value().to_string())
        .unwrap_or_default()
}
fn ban(tone: NoticeTone, title: &str, body: impl Into<SharedString>, cx: &App) -> AnyElement {
    PostureBanner::new(tone, title)
        .body(body)
        .render(cx)
        .into_any_element()
}
fn note_el(note: Option<&(bool, String)>, cx: &App) -> Option<AnyElement> {
    let (ok, msg) = note?;
    Some(
        PostureBanner::new(pick(*ok, InfoBlue, ErrorRed), msg.clone())
            .render(cx)
            .into_any_element(),
    )
}

#[derive(Clone, Copy)]
enum AntAct {
    Plain(&'static str),
    BuyerStart(bool),
    WithAmount(&'static str),
    LinkPayout,
}

impl WorkWorkbenchView {
    pub(crate) fn ensure_antseed_inputs_mounted(&mut self, w: &mut Window, cx: &mut Cx) {
        let st = &mut self.local.antseed_cockpit;
        for (slot, ph) in [
            (
                &mut st.try_prompt_input,
                "Ask the local Antseed buyer a quick test prompt…",
            ),
            (
                &mut st.colony_join_input,
                "Paste Colony Join flags or wss:// pool URL…",
            ),
            (
                &mut st.payout_wallet_input,
                "0x… Base payout wallet address",
            ),
            (&mut st.ants_amount_input, "Amount (optional, e.g. 10.0)"),
        ] {
            if slot.is_none() {
                *slot = Some(cx.new(|cx| InputState::new(w, cx).placeholder(ph)));
            }
        }
    }

    fn spawn_slot<T: Send + 'static>(
        &mut self,
        slot_fn: fn(&mut AntseedCockpitState) -> &mut WorkAsyncSlot,
        gate: (Option<Instant>, bool, Option<bool>),
        work: impl FnOnce() -> T + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Cx) + 'static,
        cx: &mut Cx,
    ) {
        let (ttl, force, locked) = gate;
        if !self.is_visible || locked == Some(true) || self.break_ui_mode(cx) != BreakUiMode::Normal
        {
            return;
        }
        let s = slot_fn(&mut self.local.antseed_cockpit);
        if !force && (s.is_active() || ttl.is_some_and(|t| t.elapsed() < COCKPIT_TTL)) {
            return;
        }
        let gid = s.cancel();
        s.busy = true;
        let abort = s.abort.clone();
        let ok = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &abort,
            move |t, cx| t.work_guard(gid, false, cx),
            move |f| (!f.load(Ordering::Acquire)).then(work),
            move |t, out, cx| {
                slot_fn(&mut t.local.antseed_cockpit).finish();
                if let Some(v) = out.flatten() {
                    apply(t, v, cx);
                    cx.notify();
                }
            },
        );
        if !ok {
            slot_fn(&mut self.local.antseed_cockpit).finish();
        }
    }

    pub(crate) fn refresh_antseed_runtime_async(
        &mut self,
        s: &AppSession,
        force: bool,
        probe: bool,
        cx: &mut Cx,
    ) {
        let (svc, at) = (
            self.service.clone(),
            self.local.antseed_cockpit.runtime_checked_at,
        );
        self.spawn_slot(
            |c| &mut c.runtime_slot,
            (at, force, Some(s.locked)),
            move || svc.antseed_sync_runtime_health(probe),
            |t, rt, _| {
                if let Some(c) = rt.colony.last_payout_code.clone() {
                    t.local.antseed_cockpit.last_payout_code = Some(c);
                }
                t.local.antseed_cockpit.runtime = LiveLoadState::Loaded(rt);
                t.local.antseed_cockpit.runtime_checked_at = Some(Instant::now());
            },
            cx,
        );
    }

    pub(crate) fn load_antseed_wallet_async(&mut self, cx: &mut Cx) {
        let (svc, lk) = (self.service.clone(), self.session.read(cx).locked);
        self.spawn_slot(
            |c| &mut c.wallet_slot,
            (None, true, Some(lk)),
            move || svc.antseed_read_desktop_wallet_status(),
            |t, w, _| t.local.antseed_cockpit.wallet = LiveLoadState::Loaded(w),
            cx,
        );
        cx.notify();
    }

    pub(crate) fn run_antseed_owner_action(&mut self, req: AntseedActionRequest, cx: &mut Cx) {
        if !self.is_visible || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let (s, svc) = (self.session.read(cx).clone(), self.service.clone());
        self.local.antseed_cockpit.action_note = Some((true, format!("Running {}…", req.action)));
        self.spawn_slot(
            |c| &mut c.action_slot,
            (None, true, None),
            move || svc.antseed_execute_owner_action(req),
            move |t, res, cx| {
                match res {
                    Ok(AntseedActionOutcome {
                        summary,
                        detail,
                        payout_code,
                        ..
                    }) => {
                        let msg = detail
                            .filter(|d| !d.is_empty())
                            .map_or(summary.clone(), |d| format!("{summary} ({d})"));
                        if let Some(code) = payout_code {
                            t.local.antseed_cockpit.last_payout_code = Some(code);
                        }
                        t.local.antseed_cockpit.action_note = Some((true, msg));
                    }
                    Err(e) => t.local.antseed_cockpit.action_note = Some((false, e)),
                }
                t.refresh_antseed_runtime_async(&s, true, false, cx);
                t.refresh_antseed_cockpit_async(&s, true, cx);
            },
            cx,
        );
        cx.notify();
    }

    pub(crate) fn run_antseed_try_ask(&mut self, cx: &mut Cx) {
        let s = self.session.read(cx).clone();
        if !self.is_visible || s.locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let prompt = read_inp(&self.local.antseed_cockpit.try_prompt_input, cx);
        let model = self
            .antseed_nav()
            .selected_offer
            .map(|o| o.route.unwrap_or(o.model_id))
            .or_else(|| match &self.local.antseed_cockpit.buyer_probe {
                LiveLoadState::Loaded(AntseedBuyerProbeOutcome::Ready { model_ids, .. }) => {
                    model_ids.first().cloned()
                }
                _ => None,
            })
            .unwrap_or_default();
        let (svc, req_v) = (self.service.clone(), self.local.antseed_require_verifier);
        self.local.antseed_cockpit.try_ask_outcome = None;
        self.spawn_slot(
            |c| &mut c.try_ask_slot,
            (None, true, Some(s.locked)),
            move || svc.antseed_try_ask(&model, &prompt, req_v),
            move |t, res, cx| match res {
                Ok(out) => {
                    // Preserve user's draft prompt intact on errors (esp. VerifierMismatch).
                    if let AntseedTryAskOutcome::VerifierMismatch { ref pinned, .. } = out
                        && let Some(p) = pinned.clone()
                    {
                        t.local.antseed_confirming_repair = Some(p);
                    }
                    t.local.antseed_cockpit.try_ask_outcome = Some(out);
                }
                Err(detail) => {
                    t.local.antseed_cockpit.try_ask_outcome =
                        Some(AntseedTryAskOutcome::Failed { detail });
                    t.refresh_antseed_runtime_async(&s, true, false, cx);
                }
            },
            cx,
        );
        cx.notify();
    }

    fn import_join(&mut self, raw: &str, name: Option<String>, s: &AppSession, cx: &mut Cx) {
        match self.service.antseed_colony_import_join(raw) {
            Ok(p) => {
                let msg = name.map_or_else(
                    || {
                        format!(
                            "Imported Colony join plan ({} · {}).",
                            p.service,
                            ColonyPlan::normalized_pool_url(&p.pool)
                        )
                    },
                    |n| format!("Imported {n} (service: {}).", p.service),
                );
                self.local.antseed_cockpit.action_note = Some((true, msg));
                self.refresh_antseed_runtime_async(s, true, false, cx);
            }
            Err(e) => self.local.antseed_cockpit.action_note = Some((false, e)),
        }
        cx.notify();
    }

    pub(crate) fn apply_colony_join_input(&mut self, cx: &mut Cx) {
        let (raw, s) = (
            read_inp(&self.local.antseed_cockpit.colony_join_input, cx),
            self.session.read(cx).clone(),
        );
        self.import_join(&raw, None, &s, cx);
    }

    pub(crate) fn pick_colony_join_file(&mut self, cx: &mut Cx) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select Antseed Colony Join (.command) file".into()),
        });
        let s = self.session.read(cx).clone();
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let res = cloak_core::storage::read_bounded_regular_file_if_present(
                &path,
                64 * 1024,
                "colony-join-file",
            );
            _ = weak.update(cx, |t, cx| match res {
                Ok(Some(b)) => {
                    let n = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Join file".into());
                    t.import_join(&String::from_utf8_lossy(&b), Some(n), &s, cx);
                }
                Ok(None) => {
                    t.local.antseed_cockpit.action_note =
                        Some((false, "Selected Join file no longer exists.".into()));
                    cx.notify();
                }
                Err(e) => {
                    t.local.antseed_cockpit.action_note =
                        Some((false, format!("Could not read Join file: {e}")));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn update_colony_plan_quick(
        &mut self,
        f: impl FnOnce(&mut ColonyPlan),
        cx: &mut Cx,
    ) {
        let s = self.session.read(cx).clone();
        let mut plan = self
            .local
            .antseed_cockpit
            .runtime
            .loaded()
            .map(|r| r.colony.plan.clone())
            .unwrap_or_default();
        f(&mut plan);
        match self.service.antseed_colony_save_plan(plan) {
            Ok(_) => {
                self.local.antseed_cockpit.action_note =
                    Some((true, "Updated Colony serving plan.".into()));
                self.refresh_antseed_runtime_async(&s, true, false, cx);
            }
            Err(e) => self.local.antseed_cockpit.action_note = Some((false, e)),
        }
        cx.notify();
    }

    pub(crate) fn refresh_antseed_cockpit_async(
        &mut self,
        s: &AppSession,
        force: bool,
        cx: &mut Cx,
    ) {
        self.refresh_antseed_runtime_async(s, force, force, cx);
        let Some(dir) = self.data_dir() else { return };
        let at = self.local.antseed_cockpit.ledger_checked_at;
        self.spawn_slot(
            |c| &mut c.ledger_slot,
            (at, force, Some(s.locked)),
            move || read_antseed_colony_ledger_readonly(&dir),
            |t, res, _| {
                t.local.antseed_cockpit.ledger = res.map_or_else(
                    |reason| LiveLoadState::Error { reason },
                    LiveLoadState::Loaded,
                );
                t.local.antseed_cockpit.ledger_checked_at = Some(Instant::now());
            },
            cx,
        );
    }

    pub(crate) fn refresh_overview_heatmap_async(
        &mut self,
        s: &AppSession,
        force: bool,
        cx: &mut Cx,
    ) {
        let Some(dir) = self.data_dir() else { return };
        let at = self.local.antseed_cockpit.heatmap_checked_at;
        self.spawn_slot(
            |c| &mut c.heatmap_slot,
            (at, force, Some(s.locked)),
            move || {
                read_work_activity_heatmap_readonly(&dir, chrono::Utc::now(), OVERVIEW_HEATMAP_DAYS)
            },
            |t, snap, _| {
                t.local.antseed_cockpit.heatmap = LiveLoadState::Loaded(snap);
                t.local.antseed_cockpit.heatmap_checked_at = Some(Instant::now());
            },
            cx,
        );
    }

    fn nav_to(&mut self, target: CloakDestination, w: &mut Window, cx: &mut Cx) {
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, cx| {
                ws.navigate_with_return(
                    "Work → Antseed",
                    CloakDestination::Work {
                        sub: WorkSubRoute::Antseed,
                        item_id: None,
                    },
                    target,
                    w,
                    cx,
                )
            });
        }
    }

    fn effective_ledger(&self, s: &AppSession, cx: &App) -> AntseedColonyLedgerFile {
        if let Some(p) = preview_colony_ledger(self.break_ui_mode(cx)) {
            return p;
        }
        if s.locked {
            return AntseedColonyLedgerFile::default();
        }
        self.local
            .antseed_cockpit
            .ledger
            .loaded()
            .cloned()
            .unwrap_or_default()
    }

    fn wallet_positions(&self, s: &AppSession, cx: &App) -> usize {
        if s.locked {
            0
        } else {
            self.workspace
                .read_with(cx, |ws, cx| ws.funds.read(cx).positions.len())
                .unwrap_or(0)
        }
    }

    fn dispatch_ant_act(&mut self, act: AntAct, cx: &mut Cx) {
        let req = match act {
            AntAct::Plain(a) => AntseedActionRequest {
                action: a.into(),
                ..Default::default()
            },
            AntAct::BuyerStart(req_v) => AntseedActionRequest {
                action: "buyer_start".into(),
                require_verifier: req_v,
                ..Default::default()
            },
            AntAct::WithAmount(a) => AntseedActionRequest {
                action: a.into(),
                amount_usdc: Some(read_inp(&self.local.antseed_cockpit.ants_amount_input, cx))
                    .filter(|s| !s.trim().is_empty()),
                ..Default::default()
            },
            AntAct::LinkPayout => AntseedActionRequest {
                action: "colony_link_payout".into(),
                payout_wallet: Some(read_inp(
                    &self.local.antseed_cockpit.payout_wallet_input,
                    cx,
                )),
                ..Default::default()
            },
        };
        self.run_antseed_owner_action(req, cx);
    }

    fn ab(&self, id: &str, lbl: &str, kind: Btn, dis: bool, act: AntAct, cx: &Cx) -> AnyElement {
        let eid = format!("antseed-{id}");
        Btn::of(
            eid,
            lbl,
            kind,
            dis,
            cx.listener(move |t, _, _, cx| t.dispatch_ant_act(act, cx)),
        )
        .into_any_element()
    }
    fn ag(&self, id: &str, lbl: &str, dis: bool, act: AntAct, cx: &Cx) -> AnyElement {
        self.ab(id, lbl, Ghost, dis, act, cx)
    }
    fn ap(&self, id: &str, lbl: &str, dis: bool, act: AntAct, cx: &Cx) -> AnyElement {
        self.ab(id, lbl, Primary, dis, act, cx)
    }

    pub(crate) fn render_overview_heatmap(&self, s: &AppSession, cx: &mut Cx) -> AnyElement {
        let (dark, mac_si) = (
            cx.theme().is_dark(),
            is_apple_silicon_host(&self.service.platform_capabilities()),
        );
        let map = preview_overview_heatmap(self.break_ui_mode(cx)).unwrap_or_else(|| {
            if s.locked {
                empty_heatmap_28()
            } else {
                self.local
                    .antseed_cockpit
                    .heatmap
                    .loaded()
                    .cloned()
                    .unwrap_or_else(empty_heatmap_28)
            }
        });
        let (ant, db, mal, net) = (
            self.is_work_tab_live_running(WorkTabId::Antseed, s, cx),
            self.is_work_tab_live_running(WorkTabId::Darkbloom, s, cx),
            self.is_work_tab_live_running(WorkTabId::Malibu, s, cx),
            self.is_network_allowed(s),
        );
        let live_n = usize::from(ant) + usize::from(db) + usize::from(mal);
        let f_ant = pick(
            ant,
            "Serving (Colony)",
            pick(net, "Colony standby", "Paused by posture"),
        );
        let f_db = pick(
            db,
            "Serving",
            pick(mac_si, "Host standby", "macOS Apple Silicon only"),
        );
        let f_mal = pick(
            mal,
            "Host running",
            pick(mac_si, "Client & host standby", "3-OS client ready"),
        );
        let fleet = [
            (
                "work-fleet-open-antseed",
                "Antseed Colony",
                ant,
                f_ant,
                WorkTabId::Antseed,
            ),
            (
                "work-fleet-open-darkbloom",
                "Darkbloom",
                db,
                f_db,
                WorkTabId::Darkbloom,
            ),
            (
                "work-fleet-open-malibu",
                "Malibu",
                mal,
                f_mal,
                WorkTabId::Malibu,
            ),
        ]
        .map(|(id, name, run, st, tab)| {
            let dot = StatusPill::dot(pick(run, LiveGreen, Neutral), 7., cx);
            let txt = v_flex()
                .min_w_0()
                .child(div().text_xs().font_medium().truncate().child(name))
                .child(UiSurface::quiet(st, cx));
            let open = Btn::act(
                id,
                "Open",
                Ghost,
                cx.listener(move |t, _, w, cx| t.select_tab(tab, w, cx)),
            );
            h_flex()
                .flex_1()
                .min_w(px(160.))
                .px_2p5()
                .py_1p5()
                .gap_2()
                .items_center()
                .justify_between()
                .rounded(px(8.))
                .bg(cx.theme().background)
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .min_w_0()
                        .gap_1p5()
                        .items_center()
                        .child(dot)
                        .child(txt),
                )
                .child(open)
        });
        let wks = ["3w ago", "2w ago", "Last wk", "This wk"];
        let grid = map.days.chunks(7).enumerate().map(|(w_ix, ch)| {
            let cells = ch.iter().enumerate().map(|(d_ix, d)| {
                let (tip, tt) = (day_tip(d), day_tip(d));
                div()
                    .id(format!("work-heatmap-day-{}", w_ix * 7 + d_ix))
                    .flex_1()
                    .h(px(16.))
                    .min_w(px(14.))
                    .rounded(px(3.))
                    .bg(cell_bg(d.level, dark, cx))
                    .border_1()
                    .border_color(cx.theme().border)
                    .role(Role::Status)
                    .aria_label(tip)
                    .tooltip(move |w, cx| Tooltip::new(tt.clone()).build(w, cx))
                    .test_support()
            });
            let wlbl = div()
                .w(px(48.))
                .flex_shrink_0()
                .child(UiSurface::quiet(wks.get(w_ix).copied().unwrap_or(""), cx));
            h_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .items_center()
                .child(wlbl)
                .children(cells)
        });
        let sum = if s.locked {
            "Unlock Cloak to inspect durable activity.".into()
        } else if map.total_events == 0 {
            format!("0 recorded events · Live engines: {live_n}/3")
        } else {
            format!(
                "{} active · {} total (Colony: {} · Other Work: {}) · Live: {live_n}/3",
                Format::plural(map.active_days, "day", "days"),
                Format::thousands(u64::from(map.total_events)),
                Format::thousands(u64::from(map.antseed_colony_events)),
                Format::thousands(u64::from(map.other_work_events))
            )
        };
        let legend = h_flex()
            .gap_1()
            .items_center()
            .flex_shrink_0()
            .child(UiSurface::quiet("Less", cx))
            .children((0u8..=4).map(|l| {
                div()
                    .size(px(10.))
                    .rounded(px(2.))
                    .bg(cell_bg(l, dark, cx))
                    .border_1()
                    .border_color(cx.theme().border)
            }))
            .child(UiSurface::quiet("More", cx));
        let foot = pick(
            map.total_events == 0,
            "Activity populates from durable Colony serving and Work logs (zero fabricated counts).",
            "28-day UTC utilization across Antseed Colony, Darkbloom, Malibu, Pearl, Arkhai, POIDH, IMD, and Bio.",
        );
        UiSurface::card("work-overview-heatmap", cx)
            .role(Role::Region)
            .aria_label("Serving Fleet & 28-Day Activity")
            .child(
                PageHeader::new("Serving Fleet & 28-Day Activity")
                    .compact()
                    .subtitle(sum)
                    .right(legend)
                    .render(cx),
            )
            .child(
                h_flex()
                    .id("work-overview-serving-fleet")
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .flex_wrap()
                    .children(fleet),
            )
            .child(
                v_flex()
                    .id("work-overview-heatmap-grid")
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .children(grid),
            )
            .child(UiSurface::quiet(foot, cx))
            .test_support()
            .into_any_element()
    }

    pub(crate) fn render_antseed_cockpit(&self, s: &AppSession, cx: &mut Cx) -> Div {
        let (nav, hro, ledger) = (
            self.antseed_nav(),
            self.read_only_antseed_health(s),
            self.effective_ledger(s, cx),
        );
        let (h, net) = (&hro.health, self.is_network_allowed(s));
        let dis = !net || s.locked;
        let (pv, ps) = serving_posture_summary(&hro, net, s.locked);
        let (vv, vs) =
            verifier_cockpit_summary(hro.verifier.as_ref(), self.local.antseed_require_verifier);
        let inst = self
            .host_readonly
            .read(cx)
            .host
            .local_models
            .iter()
            .filter(|m| m.installed)
            .count();
        let mv = if !ledger.sessions.is_empty() {
            Format::plural(ledger.sessions.len(), "active session", "active sessions")
        } else {
            format!("{} local · {inst} ready", h.local_model_count)
        };
        let lsub = h
            .colony_memory_lease_bytes
            .or_else(|| ledger.sessions.first().and_then(|x| x.memory_lease_bytes))
            .map_or_else(
                || "No active MemoryGovernor lease".into(),
                |b| format!("{} MemoryGovernor lease", Format::bytes(b)),
            );
        let wpos = self.wallet_positions(s, cx);
        let (wv, ws) = if s.locked {
            (
                "Locked".into(),
                "Unlock to inspect settlement ledger".into(),
            )
        } else if ledger.ledger_present {
            let st = Format::usd_micros(ledger.settlement.settled_claimable_micro_usd);
            let lk = ledger
                .settlement
                .short_payout_wallet()
                .map_or_else(|| "Payout unlinked".into(), |w| format!("Payout {w}"));
            let est = Format::usd_micros(ledger.settlement.pool_est_today_micro_usd);
            (
                format!("{st} USDC"),
                format!("Claimable · Est. today {est} · {lk}"),
            )
        } else {
            let note = if wpos > 0 {
                format!(
                    "{} in Private Funds · Durable ledger separate from UI receipts",
                    Format::plural(wpos, "wallet position", "wallet positions")
                )
            } else {
                "Durable settlement ledger · Separate from UI receipts".into()
            };
            ("$0.00 USDC".into(), note)
        };
        use AntseedSubTab as Tab;
        let active = nav.active_sub_tab;
        let body = match active {
            Tab::Colony => self.render_ant_colony_tab(&hro, &ledger, dis, cx),
            Tab::Network => self.render_antseed_network_tab(s, &nav, cx),
            Tab::Use => self.render_ant_use_tab(
                &nav,
                hro.buyer_loopback_url.clone(),
                hro.verifier.clone(),
                dis,
                cx,
            ),
            Tab::Serve => self.render_ant_serve_tab(&hro, dis, cx),
            Tab::Ants => self.render_ant_ants_tab(&hro, &ledger, dis, cx),
        };
        let hdr_s = format!(
            "Serve local inference with Antseed Colony · Read: {} · Approval: {}",
            ANTSEED_MCP_READ_TOOLS.join(", "),
            ANTSEED_MCP_PROPOSE_TOOLS.join(", ")
        );
        let wt = cx.weak_entity();
        let tabs = SectionTabs::choices("antseed-tab", Tab::ITEMS, active, move |tab, w, cx| {
            _ = wt.update(cx, |t, cx| t.set_antseed_sub_tab(tab, w, cx));
        });
        let run_s = format!(
            "Colony: {} · Buyer: {} · Seller: {} · Yield: {}",
            h.colony_phase, h.buyer_state, h.seller_state, h.serving_yield_state
        );
        let metrics = MetricStrip::render(
            [
                MetricItem::new("Serving Posture", pv).subtitle(ps),
                MetricItem::new("Pinned Verifier", vv).subtitle(vs),
                MetricItem::new("Colony & Models", mv).subtitle(lsub),
                MetricItem::new("Wallet & Settlement", wv).subtitle(ws),
            ],
            cx,
        );
        let m_el = div()
            .id("antseed-cockpit-metrics")
            .w_full()
            .role(Role::Region)
            .aria_label("Antseed Serving Cockpit Metrics")
            .child(metrics)
            .test_support();
        let funds = matches!(active, Tab::Colony | Tab::Ants).then(|| {
            Btn::act(
                "antseed-funds",
                "Private Funds…",
                Ghost,
                cx.listener(|t, _, w, cx| {
                    t.nav_to(
                        CloakDestination::PrivateFunds {
                            sub: PrivateFundsSubRoute::Overview,
                        },
                        w,
                        cx,
                    )
                }),
            )
        });
        let bound = "Colony uses P-256 E2EE to your local engine (no GPU TEE witness); buyer requests pass through Privacy Shield.";
        let page = FormPageBuilder::new("antseed-cockpit-root")
            .gap(8.)
            .standalone(
                UiSurface::section_header(
                    "Antseed · Serving Inference with Colony",
                    Some(hdr_s.into()),
                    cx,
                ),
                cx,
            )
            .when_some(hro.error.clone(), |b, e| {
                b.banner(Neutral, "Antseed health readout", Some(e.into()), cx)
            })
            .standalone(m_el, cx)
            .standalone(self.render_handoffs(&hro, inst, wpos, s.locked, cx), cx)
            .standalone(tabs, cx)
            .standalone(body, cx)
            .when_some(funds, |b, f| b.standalone(f, cx))
            .bare_section("antseed-health-group", cx)
            .kv(
                "Plane-A Operational Health (Read-Only)",
                run_s,
                pick(h.tool_installed, "Installed", "Not installed"),
                cx,
            )
            .kv(
                "Honest Serving & Privacy Boundary",
                bound,
                "Plane-A isolated",
                cx,
            )
            .finish(cx);
        UiSurface::col().child(page)
    }

    fn render_handoffs(
        &self,
        hro: &AntseedHealthReadout,
        inst: usize,
        wpos: usize,
        lk: bool,
        cx: &Cx,
    ) -> AnyElement {
        let lbl = |b: &str, n: usize, suf: &str| {
            if n > 0 {
                format!("{b} ({n}{suf})")
            } else {
                b.into()
            }
        };
        let nav = |id: &'static str, txt: String, dst: CloakDestination| {
            Btn::act(
                id,
                txt,
                Ghost,
                cx.listener(move |t, _, w, cx| t.nav_to(dst.clone(), w, cx)),
            )
        };
        let head = UiSurface::section_header(
            "Desktop Runtime Handoffs",
            Some(
                "Reuse downloaded local weights, review agent proposals, or reconcile Base USDC."
                    .into(),
            ),
            cx,
        );
        let bar = ActionBar::new("antseed-handoffs-bar")
            .leading(head)
            .secondary(Btn::act(
                "antseed-handoff-models",
                lbl("Local Models", inst, ""),
                Ghost,
                cx.listener(|t, _, w, cx| t.open_local_models_from_antseed(w, cx)),
            ))
            .secondary(nav(
                "antseed-handoff-agent",
                lbl("Agent Home", hro.pending_proposals, " pending"),
                CloakDestination::Apps {
                    sub: AppsSubRoute::AgentHome,
                },
            ))
            .secondary(nav(
                "antseed-handoff-wallet",
                lbl("Desktop Wallet", pick(lk, 0, wpos), ""),
                CloakDestination::PrivateFunds {
                    sub: PrivateFundsSubRoute::Overview,
                },
            ))
            .secondary(nav(
                "antseed-handoff-chat",
                "Test in Chat".into(),
                CloakDestination::Chat { item_id: None },
            ))
            .render(cx);
        UiSurface::card("antseed-desktop-handoffs", cx)
            .role(Role::Region)
            .aria_label("Antseed Desktop Runtime Handoffs")
            .child(bar)
            .test_support()
            .into_any_element()
    }

    fn local_models_row(&self, cx: &Cx) -> AnyElement {
        let ns: Vec<_> = self
            .host_readonly
            .read(cx)
            .host
            .local_models
            .iter()
            .filter(|m| m.installed)
            .take(2)
            .map(|m| m.display_name.as_str())
            .collect();
        let det = if ns.is_empty() {
            "Download or start a local engine in Local → Models to serve Colony.".into()
        } else {
            format!("Ready for zero-download Colony reuse · {}", ns.join(", "))
        };
        Row::action(
            "Local Models",
            det,
            (
                "antseed-open-local-models",
                "Open Local → Models",
                Ghost,
                false,
            ),
            cx.listener(|t, _, w, cx| t.open_local_models_from_antseed(w, cx)),
            cx,
        )
    }

    fn render_ant_colony_tab(
        &self,
        hro: &AntseedHealthReadout,
        ledger: &AntseedColonyLedgerFile,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let (h, rt, mac, busy) = (
            &hro.health,
            self.local.antseed_cockpit.runtime.loaded(),
            self.service.platform_capabilities().os == "macos",
            self.local.antseed_cockpit.action_slot.is_active(),
        );
        let col = rt.map(|r| &r.colony);
        let phase = col.map_or(h.colony_phase.as_str(), |c| c.phase.as_str());
        let status = if mac {
            col.map(|c| c.phase.replace('_', " "))
                .or_else(|| hro.colony_status.as_deref().map(|s| s.replace('_', " ")))
                .unwrap_or_else(|| "Idle".into())
        } else {
            "Gated pending sandbox confinement & drain-stop".into()
        };
        let plan_ok = col.map_or(h.colony_plan_ready, |c| c.plan_ready);
        let mem = col
            .and_then(|c| c.memory_lease_bytes)
            .or(h.colony_memory_lease_bytes)
            .map_or_else(|| "No active lease".into(), Format::bytes);
        let suf = hro
            .colony_step
            .as_deref()
            .filter(|_| mac)
            .map(|s| format!(" {s}"))
            .unwrap_or_default();
        let host = format!(
            "{} · {} · Memory {mem} · {} · {} local · {} downloaded.{suf}",
            pick(h.host_on_battery, "On battery", "Plugged in"),
            pick(h.host_high_thermal, "Running hot", "Normal temperature"),
            pick(plan_ok, "Plan ready", "Plan incomplete"),
            h.local_model_count,
            h.downloaded_cloak_model_count
        );
        let mut rows = vec![Row::kv_sub("Colony Serving Readiness", host, status, cx)];
        rows.extend(note_el(self.local.antseed_cockpit.action_note.as_ref(), cx));
        if let Some(m) = col.and_then(|c| c.last_message.as_ref()) {
            rows.push(Row::kv_sub(
                "Live Worker Status",
                m.clone(),
                phase.to_owned(),
                cx,
            ));
        }
        if h.external_colony_running {
            rows.push(ban(
                SecurityOrange,
                "Colony",
                "Quit the standalone Antseed Colony app before starting Cloak’s built-in worker.",
                cx,
            ));
        }
        if h.colony_free_limit_needed || col.is_some_and(|c| c.free_limit_needed) {
            rows.push(ban(
                SecurityOrange,
                "Colony",
                "Set Free requests/hr above 0 for the Free pool.",
                cx,
            ));
        }
        let plan = col.map(|c| &c.plan);
        let psum = match plan {
            Some(p) if !p.pool.trim().is_empty() => format!("Pool {} · Service {} · Local {} ({}) · Free {}/hr",
                Format::end_truncate(p.pool.trim(), 36), non_empty(&p.service, "unset"),
                non_empty(&p.model_id, "unset"), non_empty(&p.local_base_url, "no loopback URL"), p.free_per_hour),
            _ => "Import a Colony Join (.command) file or paste flags below (pure-data parser; never executes shell code).".into(),
        };
        let pick_spec = (
            "antseed-colony-pick-join",
            "Import .command File…",
            Ghost,
            dis || busy,
        );
        rows.push(Row::view_action(
            "Colony Join Plan",
            psum,
            pick_spec,
            Self::pick_colony_join_file,
            cx,
        ));
        if let Some(inp) = self.local.antseed_cockpit.colony_join_input.as_ref() {
            let apply_b = Btn::view(
                "antseed-colony-apply-join",
                "Apply Join Flags",
                Ghost,
                dis || busy,
                Self::apply_colony_join_input,
                cx,
            );
            rows.push(
                UiSurface::input_bar("antseed-colony-join-input", Some(inp), apply_b)
                    .into_any_element(),
            );
        }
        let bid = self
            .host_readonly
            .read(cx)
            .host
            .local_models
            .iter()
            .find(|m| m.installed)
            .map(|m| m.id.clone())
            .unwrap_or_else(|| "qwen3.5-9b".into());
        let cur_free = plan.map_or(0, |p| p.free_per_hour);
        let bind_lbl = format!("Use Local ({})", Format::end_truncate(&bid, 24));
        let bind_btn = Btn::view(
            "antseed-colony-bind-local",
            bind_lbl,
            Ghost,
            dis || busy,
            move |t, cx| {
                let id = bid.clone();
                t.update_colony_plan_quick(
                    move |p| {
                        if p.local_base_url.trim().is_empty() {
                            p.local_base_url = "http://127.0.0.1:11434".into();
                        }
                        p.model_id = id;
                    },
                    cx,
                );
            },
            cx,
        );
        let free_bar = UiSurface::bar()
            .gap_1()
            .child(bind_btn)
            .children([0u32, 10, 30, 60].map(|r| {
                let (id, lbl) = (format!("antseed-colony-free-{r}"), format!("Free {r}/hr"));
                Btn::view(
                    id,
                    lbl,
                    pick(cur_free == r, Primary, Ghost),
                    dis || busy,
                    move |t, cx| t.update_colony_plan_quick(|p| p.free_per_hour = r, cx),
                    cx,
                )
            }));
        let qsub = "Reuse a running loopback local engine (zero extra download) and set hourly free-pool allowance.";
        rows.push(Row::sub("Local Model & Free Quota", qsub, free_bar, cx));
        let running = matches!(
            phase,
            "connecting" | "waiting" | "sharing" | "paused" | "retrying"
        );
        let unsafe_st = !mac || h.external_colony_running || h.host_high_thermal;
        let ctrl: AnyElement = if running {
            let pr = if phase == "paused" {
                self.ap(
                    "colony-resume",
                    "Resume Colony",
                    dis || busy,
                    AntAct::Plain("colony_resume"),
                    cx,
                )
            } else {
                self.ag(
                    "colony-pause",
                    "Pause Colony",
                    busy,
                    AntAct::Plain("colony_pause"),
                    cx,
                )
            };
            Btn::pair(
                pr,
                self.ag(
                    "colony-stop",
                    "Stop Colony",
                    busy,
                    AntAct::Plain("colony_stop"),
                    cx,
                ),
            )
            .into_any_element()
        } else {
            self.ap(
                "colony-start-live",
                "Start Colony (E2EE v3)",
                dis || busy || unsafe_st || !plan_ok,
                AntAct::Plain("colony_start_paid"),
                cx,
            )
        };
        let wsub = "Acquires a checkpointable MemoryGovernor lease and serves P-256 E2EE v3 requests directly.";
        rows.push(Row::sub("Built-In Pure-Rust Colony Worker", wsub, ctrl, cx));
        if ledger.sessions.is_empty() {
            let es = "No active Colony sessions recorded yet. Start a downloaded local model or join a pool to serve inference.";
            rows.push(Row::kv_sub("Active Colony Sessions", es, "Idle", cx));
        } else {
            rows.extend(
                ledger
                    .sessions
                    .iter()
                    .take(4)
                    .map(|x| colony_session_row(x, cx)),
            );
        }
        let st = &ledger.settlement;
        let settled = Format::usd_micros(st.settled_claimable_micro_usd);
        let ver_s = pick(
            st.pool_contract_verified || col.is_some_and(|c| c.pool_contract_verified),
            "Verified pool contract",
            "Unverified pool",
        );
        let pay_s = st.short_payout_wallet().map_or_else(
            || "No payout wallet linked yet".into(),
            |w| format!("Linked payout {w}"),
        );
        let sdet = format!(
            "Claimable {settled} · Pending channel {} · Pool estimates (informational): today {}, 7d {}, all-time {}. \
             {ver_s} on {} · {pay_s}. Separate from UI receipts.",
            Format::usd_micros(st.pending_channel_micro_usd),
            Format::usd_micros(st.pool_est_today_micro_usd),
            Format::usd_micros(st.pool_est_7d_micro_usd),
            Format::usd_micros(st.pool_est_total_micro_usd),
            st.chain_label(),
        );
        rows.push(Row::kv_sub(
            "Durable Earnings & Settlement",
            sdet,
            format!("{settled} USDC"),
            cx,
        ));
        if let Some(inp) = self.local.antseed_cockpit.payout_wallet_input.as_ref() {
            let link = self.ag(
                "colony-sign-payout",
                "Sign Payout Link…",
                dis || busy,
                AntAct::LinkPayout,
                cx,
            );
            rows.push(
                UiSurface::input_bar("antseed-colony-payout-input", Some(inp), link)
                    .into_any_element(),
            );
        }
        if let Some(code) = self.local.antseed_cockpit.last_payout_code.as_ref() {
            let cp = CopySecretButton::view_plain(
                "antseed-colony-copy-payout",
                "Copy Code",
                code.clone(),
                false,
                |t, cx| {
                    t.local.antseed_cockpit.action_note =
                        Some((true, "Copied antseed-link payout code to clipboard.".into()));
                    cx.notify();
                },
                cx,
            );
            rows.push(Row::sub(
                "Signed Payout Link Code",
                Format::end_truncate(code, 54),
                cp,
                cx,
            ));
        }
        rows.push(self.local_models_row(cx));
        let (verb, act) = match phase {
            "sharing" => ("Pause", "colony_pause"),
            "paused" => ("Resume", "colony_resume"),
            _ => ("Start", "colony_start_paid"),
        };
        let (lbl, ttl) = (
            format!("Propose Colony {verb}…"),
            format!("{verb} Antseed Colony Serving"),
        );
        let pspec = ("antseed-propose-colony", lbl.as_str(), act, ttl.as_str());
        rows.push(self.antseed_proposal_row(
            pspec,
            hro.colony_attestation.clone().filter(|_| mac),
            dis || (act != "colony_pause" && unsafe_st),
            cx,
        ));
        UiSurface::group_rows("antseed-colony-group", rows, cx)
            .test_support()
            .into_any_element()
    }

    fn verifier_alert_rows(
        &self,
        ver: Option<&AntseedVerifierStatus>,
        probe: &LiveLoadState<AntseedBuyerProbeOutcome>,
        req_v: bool,
        disabled: bool,
        cx: &mut Cx,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let pm = match probe {
            LiveLoadState::Loaded(AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned,
                detail,
                ..
            }) => Some((pinned.clone(), detail.clone())),
            _ => None,
        };
        let vs = ver.map(|v| v.status.as_str());
        if vs.is_some_and(|s| s == "drifted" || (s == "missing" && req_v) || s == "unsafe_path")
            || pm.is_some()
        {
            let ttl = match vs {
                Some("unsafe_path") => "Unsafe plugins folder",
                Some("drifted") => "Verifier version drift",
                Some("missing") => "Prepare pinned verifier before serving",
                _ => "Verifier version conflict",
            };
            let body = ver
                .and_then(|v| v.detail.clone())
                .or_else(|| pm.as_ref().map(|(_, d)| d.clone()))
                .unwrap_or_else(|| "Pinned verifier needs attention before starting.".into());
            let pin_c = ver
                .and_then(|v| v.pinned_version.clone())
                .or_else(|| pm.and_then(|(p, _)| p));
            let act = pin_c
                .filter(|_| {
                    vs != Some("unsafe_path") && self.local.antseed_confirming_repair.is_none()
                })
                .map(|p| {
                    let lbl = format!(
                        "{} Verifier ({p})…",
                        pick(vs == Some("drifted"), "Repair", "Prepare")
                    );
                    Btn::view(
                        "antseed-repair-open",
                        lbl,
                        Primary,
                        disabled,
                        move |t, cx| {
                            t.local.antseed_confirming_repair = Some(p.clone());
                            cx.notify();
                        },
                        cx,
                    )
                    .into_any_element()
                });
            out.push(
                PostureBanner::new(SecurityOrange, ttl)
                    .body(body)
                    .maybe_action(act)
                    .render(cx)
                    .into_any_element(),
            );
        }
        if let Some(pin) = self.local.antseed_confirming_repair.clone() {
            let msg = format!(
                "Authorize with OS owner presence to run `npm install --ignore-scripts \
                 @antseed/antseed-verifier@{pin}` in ~/.antseed/plugins and auto-restart an owned buyer with --require-verifier."
            );
            let cancel = (
                "antseed-repair-cancel",
                "Cancel",
                cx.listener(|t, _, _, cx| {
                    t.local.antseed_confirming_repair = None;
                    cx.notify();
                }),
            );
            let confirm = (
                "antseed-repair-confirm",
                "Confirm with OS Auth & Prepare",
                Primary,
                disabled,
                cx.listener(|t, _, _, cx| t.execute_antseed_verifier_repair(cx)),
            );
            out.push(
                ConfirmSheet::inline(
                    "antseed-repair-confirm-box",
                    InfoBlue,
                    "Confirm Verifier Preparation",
                    Some(msg.into()),
                    cancel,
                    confirm,
                    cx,
                )
                .into_any_element(),
            );
        }
        out
    }

    fn render_ant_use_tab(
        &self,
        nav: &AntseedProjectNav,
        url: String,
        ver: Option<AntseedVerifierStatus>,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let (rt, busy, tbusy, probe) = (
            self.local.antseed_cockpit.runtime.loaded(),
            self.local.antseed_cockpit.action_slot.is_active(),
            self.local.antseed_cockpit.try_ask_slot.is_active(),
            &self.local.antseed_cockpit.buyer_probe,
        );
        let res = match probe {
            LiveLoadState::Loaded(AntseedBuyerProbeOutcome::Ready {
                model_count,
                model_ids,
            }) => {
                let c = Format::plural(*model_count, "model discovered", "models discovered");
                if model_ids.is_empty() {
                    c
                } else {
                    format!("{c} · {}", Format::end_truncate(&model_ids.join(", "), 48))
                }
            }
            LiveLoadState::Loaded(
                AntseedBuyerProbeOutcome::VerifierMismatch { detail, .. }
                | AntseedBuyerProbeOutcome::VerificationFailed { detail },
            ) => detail.clone(),
            LiveLoadState::Loaded(AntseedBuyerProbeOutcome::Offline { reason })
            | LiveLoadState::Error { reason } => reason.clone(),
            LiveLoadState::NotLoaded => "Local buyer proxy (127.0.0.1:8377)".into(),
        };
        let disabled = dis || self.refresh_busy || busy;
        let mut rows = vec![Row::view_action(
            url,
            res,
            ("antseed-check-buyer", "Check Buyer", Ghost, disabled),
            Self::probe_antseed_buyer,
            cx,
        )];
        if let Some(r) = rt
            && (!r.cli.cli_installed || !r.cli.node_meets_minimum || !r.cli.cli_meets_minimum)
        {
            let b = format!(
                "Node.js: {} (20+ required) · @antseed/cli: {} (0.1.278+ required). {}",
                r.cli.node_version.as_deref().unwrap_or("missing"),
                r.cli.cli_version.as_deref().unwrap_or("missing"),
                r.cli.install_hint
            );
            rows.push(ban(InfoBlue, "Install @antseed/cli for P2P Buyer", b, cx));
        }
        rows.extend(note_el(self.local.antseed_cockpit.action_note.as_ref(), cx));
        if let LiveLoadState::Loaded(AntseedBuyerProbeOutcome::VerificationFailed { detail }) =
            probe
        {
            let msg =
                format!("{detail} The local buyer is reachable; pick another verified seller.");
            rows.push(ban(SecurityOrange, "Seller verification failed", msg, cx));
        }
        let req_v = self.local.antseed_require_verifier;
        let v_lbl = pick(
            req_v,
            "Verification: Required",
            "Verification: Antseed settings",
        );
        let v_btn = Btn::v_toggle(
            "antseed-require-verifier",
            v_lbl,
            req_v,
            |v, cx| {
                v.local.antseed_require_verifier = !v.local.antseed_require_verifier;
                if v.local.antseed_require_verifier {
                    let s = v.session.read(cx).clone();
                    v.refresh_antseed_runtime_async(&s, true, false, cx);
                }
                cx.notify();
            },
            cx,
        )
        .disabled(tbusy || busy);
        rows.push(Row::sub(
            "Peer Verification",
            verifier_cockpit_summary(ver.as_ref(), req_v).1,
            v_btn,
            cx,
        ));
        let (owned, v_launch) = (
            rt.is_some_and(|r| r.buyer_owned),
            rt.is_some_and(|r| r.buyer_owned && r.buyer_require_verifier),
        );
        let needs_v = req_v && !v_launch;
        let b_stat = if v_launch {
            "Managed buyer started with verification required.".into()
        } else if needs_v && owned {
            "Restart with verification to send. Your draft stays here.".into()
        } else if needs_v {
            "Stop any external buyer, then start a managed buyer with verification. Your draft stays here.".into()
        } else {
            format!(
                "State: {} · Requires OS owner approval to launch.",
                rt.map_or("unknown", |r| r.buyer_state.as_str())
            )
        };
        let mut b_ctrl = UiSurface::row_wrap();
        if owned {
            b_ctrl = b_ctrl.child(self.ag(
                "buyer-stop-live",
                "Stop Buyer",
                busy,
                AntAct::Plain("buyer_stop"),
                cx,
            ));
        }
        if !owned || needs_v {
            let lbl = pick(
                owned,
                "Restart with verification",
                pick(req_v, "Start with verification", "Start Buyer"),
            );
            b_ctrl = b_ctrl.child(self.ap(
                "buyer-start-live",
                lbl,
                disabled || tbusy,
                AntAct::BuyerStart(req_v),
                cx,
            ));
        }
        rows.push(Row::sub("Local Buyer Process", b_stat, b_ctrl, cx));
        rows.extend(self.verifier_alert_rows(ver.as_ref(), probe, req_v, disabled, cx));
        rows.extend(note_el(self.local.antseed_verifier_note.as_ref(), cx));
        if let Some(inp) = self.local.antseed_cockpit.try_prompt_input.as_ref() {
            let ask = Btn::view(
                "antseed-try-ask-send",
                pick(tbusy, "Asking…", "Try / Ask Buyer"),
                Primary,
                disabled || tbusy || needs_v,
                Self::run_antseed_try_ask,
                cx,
            );
            rows.push(
                UiSurface::input_bar("antseed-try-ask-input", Some(inp), ask).into_any_element(),
            );
        }
        if let Some(out) = self.local.antseed_cockpit.try_ask_outcome.as_ref() {
            rows.push(match out {
                AntseedTryAskOutcome::Answer {
                    content,
                    model,
                    prompt_tokens,
                    completion_tokens,
                } => Row::kv_sub(
                    format!("Buyer Answer · {model}"),
                    Format::end_truncate(content, 260),
                    format!("{prompt_tokens} in · {completion_tokens} out"),
                    cx,
                ),
                AntseedTryAskOutcome::VerifierMismatch { detail, .. } => ban(
                    SecurityOrange,
                    "Verifier conflict (draft preserved)",
                    detail.clone(),
                    cx,
                ),
                AntseedTryAskOutcome::VerificationFailed { detail }
                | AntseedTryAskOutcome::DepositRequired { detail }
                | AntseedTryAskOutcome::Failed { detail } => ban(
                    ErrorRed,
                    "Try / Ask failed (draft preserved)",
                    detail.clone(),
                    cx,
                ),
            });
        }
        let wbusy = self.local.antseed_cockpit.wallet_slot.is_active();
        let wsub = match self.local.antseed_cockpit.wallet.loaded() {
            Some(w) if w.error.is_none() => format!("Wallet: {} · USDC: {} · Gas: {} · {}",
                Format::end_truncate(w.wallet_address.as_deref().unwrap_or("none"), 20),
                Format::end_truncate(w.usdc_balance.as_deref().unwrap_or("unknown"), 16),
                Format::end_truncate(w.eth_gas_balance.as_deref().unwrap_or("unknown"), 16),
                Format::end_truncate(w.deposit_summary.as_deref().unwrap_or("no deposit status"), 48)),
            Some(w) => w.error.clone().unwrap_or_else(|| "Wallet check failed".into()),
            None => "Inspect Base buyer identity, USDC balance, ETH gas, and deposit status (desktop-only).".into(),
        };
        let wspec = (
            "antseed-wallet-check",
            pick(wbusy, "Checking…", "Check Wallet"),
            Ghost,
            dis || wbusy,
        );
        rows.push(Row::view_action(
            "Base Buyer Wallet & Deposits",
            wsub,
            wspec,
            Self::load_antseed_wallet_async,
            cx,
        ));
        let auth_b = self.ag(
            "buyer-authorize",
            "Allow Withdrawals",
            disabled,
            AntAct::Plain("authorize_self"),
            cx,
        );
        let wd_b = self.ag(
            "buyer-withdraw",
            "Withdraw USDC…",
            disabled,
            AntAct::WithAmount("buyer_withdraw"),
            cx,
        );
        rows.push(Row::sub(
            "Buyer Deposit Controls",
            "Owner-authenticated Base USDC channel authorization & withdrawals.",
            Btn::pair(auth_b, wd_b),
            cx,
        ));
        if let Some(sel) = &nav.selected_offer {
            let rt_s = sel
                .route
                .as_deref()
                .map(|r| format!(" · {r}"))
                .unwrap_or_default();
            let od = format!(
                "Offer {} · {} · {}{rt_s}",
                sel.offer_id, sel.provider_id, sel.model_id
            );
            rows.push(Row::kv_sub(
                format!("Selected Offer · {}", sel.label),
                od,
                sel.price_label.clone(),
                cx,
            ));
        } else {
            let cb = cx.listener(|t, _, w, cx| t.browse_free_antseed_offers(w, cx));
            rows.push(Row::action(
                "No Offer Selected Yet",
                "Filter offers in Network or browse free peer offers.",
                (
                    "antseed-browse-free-cta",
                    "Browse free offers",
                    Primary,
                    false,
                ),
                cb,
                cx,
            ));
        }
        let vs = ver.as_ref().map(|v| v.status.as_str());
        let unsafe_v = req_v && vs == Some("unsafe_path");
        let bstep = if unsafe_v {
            Some(
                "Remove symlinks inside ~/.antseed/plugins before starting a verified session."
                    .into(),
            )
        } else if req_v && matches!(vs, Some("drifted" | "missing")) {
            Some(
                "Prepare the pinned verifier above before starting with verification required."
                    .into(),
            )
        } else if req_v {
            Some("Passes --require-verifier so the buyer prepares its pinned verifier before serving.".into())
        } else {
            None
        };
        let bprop = (
            "antseed-propose-buyer",
            "Propose Buyer Start…",
            "buyer_start",
            "Start Antseed P2P Buyer",
        );
        rows.push(self.antseed_proposal_row(bprop, bstep, dis || unsafe_v, cx));
        let back_cb =
            cx.listener(|t, _, w, cx| t.set_antseed_sub_tab(AntseedSubTab::Network, w, cx));
        rows.push(Row::action(
            "Network",
            "Keep these filters and sort order.",
            ("antseed-back-to-network", "← Back to Network", Ghost, false),
            back_cb,
            cx,
        ));
        UiSurface::group_rows("antseed-use-group", rows, cx)
            .test_support()
            .into_any_element()
    }

    fn render_ant_serve_tab(
        &self,
        hro: &AntseedHealthReadout,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let (rt, busy) = (
            self.local.antseed_cockpit.runtime.loaded(),
            self.local.antseed_cockpit.action_slot.is_active(),
        );
        let st = rt.map_or(hro.health.seller_state.as_str(), |r| {
            r.seller_state.as_str()
        });
        let ctrl = if rt.is_some_and(|r| r.seller_owned) {
            self.ag(
                "seller-stop-live",
                "Stop Seller",
                busy,
                AntAct::Plain("seller_stop"),
                cx,
            )
        } else {
            self.ap(
                "seller-start-live",
                "Start Seller",
                dis || busy,
                AntAct::Plain("seller_start"),
                cx,
            )
        };
        let reg = self.ag(
            "seller-register-live",
            "Register Seller",
            dis || busy,
            AntAct::Plain("seller_register"),
            cx,
        );
        let pspec = (
            "antseed-propose-seller",
            "Propose Seller Start…",
            "seller_start",
            "Start Antseed P2P Seller",
        );
        let rows = [
            Row::kv_sub(
                "Direct P2P Seller vs. Colony",
                "Direct P2P Seller requires a public host:port; Colony serves inference with zero port forwarding.",
                st.to_owned(),
                cx,
            ),
            Row::sub(
                "Managed P2P Seller Process",
                "Launch or register an owned Antseed P2P Seller behind OS owner presence.",
                Btn::pair(ctrl, reg),
                cx,
            ),
            self.local_models_row(cx),
            self.antseed_proposal_row(pspec, hro.seller_step.clone(), dis, cx),
        ];
        UiSurface::group_rows("antseed-serve-group", rows, cx).into_any_element()
    }

    fn render_ant_ants_tab(
        &self,
        hro: &AntseedHealthReadout,
        ledger: &AntseedColonyLedgerFile,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let busy = self.local.antseed_cockpit.action_slot.is_active();
        let live = self
            .local
            .antseed_cockpit
            .wallet
            .loaded()
            .and_then(|w| w.ants_summary.clone())
            .unwrap_or_else(|| {
                "Click Check Wallet in Use or Stake below after owner confirmation.".into()
            });
        let mut rows = vec![
            Row::kv_sub(
                "ANTS Staking & Rewards",
                live,
                format!("{} pending", hro.pending_proposals),
                cx,
            ),
            Row::kv_sub(
                "Colony Settlement Ledger",
                format!(
                    "Tracked on {} independently of UI receipts.",
                    ledger.settlement.chain_label()
                ),
                format!(
                    "{} USDC claimable",
                    Format::usd_micros(ledger.settlement.settled_claimable_micro_usd)
                ),
                cx,
            ),
        ];
        if let Some(inp) = self.local.antseed_cockpit.ants_amount_input.as_ref() {
            let btns = [
                ("ants-stake-live", "Stake", "stake", Primary),
                ("ants-claim-live", "Claim Rewards", "claim_rewards", Ghost),
                ("ants-extend-live", "Extend", "extend", Ghost),
                ("ants-maxlock-live", "Max Lock", "max_lock", Ghost),
                ("ants-withdraw-live", "Withdraw", "withdraw", Ghost),
            ]
            .map(|(id, lbl, act, kind)| {
                self.ab(id, lbl, kind, dis || busy, AntAct::WithAmount(act), cx)
            });
            rows.push(
                UiSurface::bar()
                    .gap_1p5()
                    .child(Input::new(inp).id("antseed-ants-amount-input").w(px(170.)))
                    .children(btns)
                    .into_any_element(),
            );
        }
        let s1 = (
            "antseed-propose-stake",
            "Propose ANTS Stake…",
            "stake",
            "Stake ANTS on Base",
        );
        let s2 = (
            "antseed-propose-reconcile",
            "Propose Earnings Reconcile…",
            "private_funds_reconcile",
            "Reconcile Antseed Earnings in Private Funds",
        );
        rows.push(self.antseed_proposal_row(s1, None, dis, cx));
        rows.push(self.antseed_proposal_row(s2, None, dis, cx));
        UiSurface::group_rows("antseed-ants-group", rows, cx).into_any_element()
    }
}

fn colony_session_row(s: &AntseedColonySessionRecord, cx: &App) -> AnyElement {
    let share = s
        .worker_share_bps
        .map(|b| format!(" · {:.1}% share", f64::from(b) / 100.0))
        .unwrap_or_default();
    let title = format!(
        "{} · {}",
        non_empty(&s.service, "Colony session"),
        non_empty(&s.model_id, "Local model")
    );
    let detail = format!(
        "{} · {} · {} · Metered {} · Free {} · Checks {}{share}",
        non_empty(&s.pool_label, "Colony Pool"),
        non_empty(&s.engine, "local engine"),
        pick(s.e2ee_active, "P-256 E2EE", "Standard"),
        Format::thousands(s.metered_requests),
        Format::thousands(s.free_requests),
        Format::thousands(s.health_checks),
    );
    Row::kv_sub(title, detail, s.phase.clone(), cx)
}

#[cfg(test)]
mod tests {
    use super::{
        AntseedBuyerProbeOutcome, AntseedCockpitState, classify_antseed_buyer_http_error,
        empty_heatmap_28, serving_posture_summary, verifier_cockpit_summary,
    };
    use crate::spheres::work::schema::LiveLoadState;
    use crate::spheres::work::state::AntseedHealthReadout;
    use cloak_core::antseed_mcp::{
        AntseedColonyLedgerFile, AntseedOperationalHealthSnapshot, AntseedVerifierStatus,
    };

    #[test]
    fn buyer_http_classifier_separates_verifier_mismatch_and_seller_rejection_from_offline() {
        let mismatch_text = b"Pinned peer 0c90 failed required verification (verifier not prepared: Plugin \"@antseed/antseed-verifier\" is version-locked to 0.1.13 but version 0.1.14 is installed.)";
        assert_eq!(
            classify_antseed_buyer_http_error(502, mismatch_text),
            AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned: Some("0.1.13".into()),
                installed: Some("0.1.14".into()),
                detail:
                    "Verifier version conflict: 0.1.14 installed, 0.1.13 required by @antseed/cli."
                        .into(),
            }
        );

        let mismatch_json = br#"{"error":{"message":"Plugin \"@antseed/antseed-verifier\" is version-locked to 0.1.15 but it is not installed."}}"#;
        assert_eq!(
            classify_antseed_buyer_http_error(503, mismatch_json),
            AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned: Some("0.1.15".into()),
                installed: None,
                detail: "Pinned verifier @antseed/antseed-verifier@0.1.15 is not prepared yet."
                    .into(),
            }
        );

        let rejected = b"Pinned peer 0c90 failed required verification";
        assert_eq!(
            classify_antseed_buyer_http_error(502, rejected),
            AntseedBuyerProbeOutcome::VerificationFailed {
                detail: "Antseed couldn’t verify the selected seller.".into(),
            }
        );

        assert!(matches!(
            classify_antseed_buyer_http_error(503, b"service unavailable"),
            AntseedBuyerProbeOutcome::Offline { .. }
        ));
    }

    #[test]
    fn verifier_and_serving_posture_summaries_remain_honest() {
        let aligned = AntseedVerifierStatus {
            status: "aligned".into(),
            package: "@antseed/antseed-verifier".into(),
            pinned_version: Some("0.1.13".into()),
            installed_version: Some("0.1.13".into()),
            host_peer_version: None,
            plugins_dir: "/tmp".into(),
            repair_command: None,
            detail: None,
        };
        assert_eq!(verifier_cockpit_summary(Some(&aligned), true).0, "Prepared");

        let missing = AntseedVerifierStatus {
            status: "missing".into(),
            installed_version: None,
            ..aligned
        };
        assert_eq!(verifier_cockpit_summary(Some(&missing), true).0, "Required");
        assert_eq!(
            verifier_cockpit_summary(Some(&missing), false).0,
            "Not installed"
        );

        let hro = AntseedHealthReadout {
            health: AntseedOperationalHealthSnapshot {
                colony_phase: "sharing".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            serving_posture_summary(&hro, true, false).0,
            "Serving (E2EE)"
        );
        assert_eq!(serving_posture_summary(&hro, false, false).0, "Paused");
        assert_eq!(serving_posture_summary(&hro, true, true).0, "Locked");
    }

    #[test]
    fn cockpit_posture_down_wipes_sensitive_settlement_and_heatmap_on_lock() {
        let mut st = AntseedCockpitState {
            ledger: LiveLoadState::Loaded(AntseedColonyLedgerFile::default()),
            heatmap: LiveLoadState::Loaded(empty_heatmap_28()),
            buyer_probe: LiveLoadState::Loaded(AntseedBuyerProbeOutcome::Ready {
                model_count: 2,
                model_ids: vec!["qwen3.5-9b".into()],
            }),
            ..Default::default()
        };
        st.on_posture_down(false);
        assert!(matches!(st.buyer_probe, LiveLoadState::NotLoaded));
        assert!(st.ledger.loaded().is_some());

        st.on_posture_down(true);
        assert!(matches!(st.ledger, LiveLoadState::NotLoaded));
        assert!(matches!(st.heatmap, LiveLoadState::NotLoaded));
    }
}
