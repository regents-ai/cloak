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
use cloak_ui_kit::{
    BreakUiMode, Btn, NoticeTone, act_btn, action_row, banner, btn, btn_pair, card_box,
    choice_strip, col, end_truncate, format_bytes, format_thousands, format_usd_micros,
    grouped_rows, human_plural, kv_group, kv_sub, metrics_rows, notice_banner, quiet_value,
    row_sub, row_wrap, section_sub, status_dot, v_primary, v_row_btn, v_toggle, wrap_bar,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, h_flex,
    input::{Input, InputState},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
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
        self.ledger_slot.cancel();
        self.heatmap_slot.cancel();
        self.runtime_slot.cancel();
        self.wallet_slot.cancel();
        self.action_slot.cancel();
        self.try_ask_slot.cancel();
    }

    pub(crate) fn on_posture_down(&mut self, locked: bool) {
        self.cancel_in_flight();
        self.buyer_probe = LiveLoadState::NotLoaded;
        self.try_ask_outcome = None;
        self.action_note = None;
        if locked {
            self.ledger = LiveLoadState::NotLoaded;
            self.ledger_checked_at = None;
            self.heatmap = LiveLoadState::NotLoaded;
            self.heatmap_checked_at = None;
            self.runtime = LiveLoadState::NotLoaded;
            self.runtime_checked_at = None;
            self.wallet = LiveLoadState::NotLoaded;
            self.last_payout_code = None;
        }
    }
}

/// Classifies non-2xx HTTP responses from the local Antseed buyer (`127.0.0.1:8377`) so
/// verifier pin conflicts and seller rejections stay distinct from an offline buyer.
pub(crate) fn classify_antseed_buyer_http_error(
    status: u16,
    body: &[u8],
) -> AntseedBuyerProbeOutcome {
    let bounded = &body[..body.len().min(4096)];
    let detail = serde_json::from_slice::<Value>(bounded)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .or_else(|| v.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| String::from_utf8_lossy(bounded).into_owned());
    let clean = detail.trim();
    if matches!(status, 500 | 502 | 503) {
        if let Some((pinned, installed)) = parse_verifier_mismatch_error(clean) {
            let msg = match &installed {
                Some(inst) => format!(
                    "Verifier version conflict: {inst} installed, {pinned} required by @antseed/cli."
                ),
                None => format!(
                    "Pinned verifier @antseed/antseed-verifier@{pinned} is not prepared yet."
                ),
            };
            return AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned: Some(pinned),
                installed,
                detail: msg,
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
    let offline = || AntseedBuyerProbeOutcome::Offline {
        reason: "Buyer unreachable. Start the local buyer and try again.".into(),
    };
    let connect = Some(Duration::from_secs(2));
    let Ok(client) = cloak_core::build_strict_loopback_client(connect, Duration::from_secs(5))
    else {
        return offline();
    };
    let url = format!("{ANTSEED_LOOPBACK_V1}/models");
    let Ok(mut resp) = client.get(url).send().await else {
        return offline();
    };
    let status = resp.status().as_u16();
    let limit = if resp.status().is_success() {
        2 * 1024 * 1024
    } else {
        4096
    };
    if resp.content_length().is_some_and(|n| n > limit as u64) {
        return offline();
    }
    let mut bytes = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        if bytes.len().saturating_add(chunk.len()) > limit {
            break;
        }
        bytes.extend_from_slice(&chunk);
    }
    if !resp.status().is_success() {
        return classify_antseed_buyer_http_error(status, &bytes);
    }
    let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
        return AntseedBuyerProbeOutcome::Offline {
            reason: "Unreadable response from local buyer. Check status and retry.".into(),
        };
    };
    if let Some(msg) = body
        .pointer("/error/message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        && msg.contains("@antseed/antseed-verifier")
        && msg.contains("version-locked")
    {
        return classify_antseed_buyer_http_error(502, &bytes);
    }
    let Some(models) = [&body["data"], &body["models"], &body]
        .into_iter()
        .find_map(Value::as_array)
    else {
        return AntseedBuyerProbeOutcome::Offline {
            reason: "No buyer model list. Check the buyer and retry.".into(),
        };
    };
    let model_ids = models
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
        model_count: models.len(),
        model_ids,
    }
}

pub(crate) fn verifier_cockpit_summary(
    verifier: Option<&AntseedVerifierStatus>,
    require_verifier: bool,
) -> (&'static str, String) {
    match verifier.map(|v| v.status.as_str()) {
        Some("aligned") => {
            let pin = verifier
                .and_then(|v| v.pinned_version.as_deref())
                .unwrap_or("pinned");
            ("Prepared", format!("Pinned verifier v{pin} installed"))
        }
        Some("drifted") => {
            let inst = verifier
                .and_then(|v| v.installed_version.as_deref())
                .unwrap_or("?");
            let pin = verifier
                .and_then(|v| v.pinned_version.as_deref())
                .unwrap_or("?");
            ("Drift", format!("{inst} installed · {pin} pinned"))
        }
        Some("missing") if require_verifier => {
            let pin = verifier
                .and_then(|v| v.pinned_version.as_deref())
                .unwrap_or("pinned");
            ("Required", format!("Prepare v{pin} before starting"))
        }
        Some("missing") => {
            let pin = verifier
                .and_then(|v| v.pinned_version.as_deref())
                .unwrap_or("pinned");
            ("Not installed", format!("v{pin} available on demand"))
        }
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
    net_allowed: bool,
    locked: bool,
) -> (&'static str, String) {
    let h = &hro.health;
    if locked {
        return ("Locked", "Unlock Cloak to inspect live serving".into());
    }
    if !net_allowed {
        return ("Paused", "Blocked by Settings privacy posture".into());
    }
    let fail =
        h.buyer_state == "failed" || h.seller_state == "failed" || h.colony_phase == "failed";
    let (buyer, seller, colony) = antseed_activity(h);
    let state = match (colony, buyer, seller) {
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
    let detail = format!(
        "Colony: {} · Buyer: {} · Seller: {}",
        h.colony_phase, h.buyer_state, h.seller_state
    );
    (state, detail)
}

#[cfg(not(any(debug_assertions, feature = "fixture-pilot")))]
fn preview_colony_ledger(_: BreakUiMode) -> Option<AntseedColonyLedgerFile> {
    None
}

#[cfg(any(debug_assertions, feature = "fixture-pilot"))]
fn preview_colony_ledger(mode: BreakUiMode) -> Option<AntseedColonyLedgerFile> {
    use cloak_core::antseed_mcp::{AntseedDailyUtilization, AntseedDurableSettlement};
    if matches!(mode, BreakUiMode::Normal | BreakUiMode::Empty) {
        return None;
    }
    let service = if mode == BreakUiMode::WorstCase {
        "qwen3.5-27b-very-long-colony-service-identifier-0123456789"
    } else {
        "qwen3.5-9b"
    };
    Some(AntseedColonyLedgerFile {
        schema_version: 1,
        ledger_present: true,
        settlement: AntseedDurableSettlement {
            settled_claimable_micro_usd: 14_820_000,
            pending_channel_micro_usd: 1_950_000,
            pool_est_today_micro_usd: 3_400_000,
            pool_est_7d_micro_usd: 18_250_000,
            pool_est_total_micro_usd: 62_100_000,
            chain_id: 8453,
            pool_contract_verified: true,
            linked_payout_wallet: Some("0x42a9000000000000000000000000000000007e3b".into()),
            worker_address: Some("0x91c0000000000000000000000000000000002f10".into()),
            last_report_at: Some("2026-12-20T18:00:00Z".into()),
        },
        sessions: vec![AntseedColonySessionRecord {
            service: service.into(),
            pool_label: "Base Colony Pool (Verified)".into(),
            model_id: "Qwen3.5-9B-4bit".into(),
            engine: "mlx-serve".into(),
            phase: "sharing".into(),
            e2ee_active: true,
            metered_requests: 148,
            free_requests: 19,
            health_checks: 42,
            worker_share_bps: Some(8500),
            memory_lease_bytes: Some(10 * 1024 * 1024 * 1024),
            updated_at: Some("2026-12-20T17:58:00Z".into()),
        }],
        daily: vec![AntseedDailyUtilization {
            date_utc: "2026-12-20".into(),
            requests_served: 167,
            serving_minutes: 310,
            settled_micro_usd: 3_400_000,
        }],
    })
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
    let today = chrono::Utc::now().date_naive();
    let pattern: [u32; OVERVIEW_HEATMAP_DAYS] = match mode {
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
    let max_day = pattern.iter().copied().max().unwrap_or(0);
    let mut snap = WorkActivityHeatmapSnapshot {
        days: Vec::with_capacity(OVERVIEW_HEATMAP_DAYS),
        max_day_events: max_day,
        ..Default::default()
    };
    for (idx, total) in pattern.into_iter().enumerate() {
        let offset = (OVERVIEW_HEATMAP_DAYS - 1 - idx) as i64;
        let date = (today - chrono::Duration::days(offset))
            .format("%Y-%m-%d")
            .to_string();
        let colony = (total * 3) / 4;
        let other = total.saturating_sub(colony);
        let level = if total == 0 {
            0
        } else if max_day <= 1 {
            4
        } else {
            1 + (((total - 1) * 3) / (max_day - 1)).min(3) as u8
        };
        if total > 0 {
            snap.active_days += 1;
        }
        snap.total_events += total;
        snap.antseed_colony_events += colony;
        snap.other_work_events += other;
        snap.days.push(WorkHeatmapDay {
            date_utc: date,
            antseed_colony: colony,
            other_work: other,
            total,
            level,
        });
    }
    Some(snap)
}

fn heatmap_cell_bg(level: u8, dark: bool, cx: &App) -> Hsla {
    if level == 0 {
        return cx.theme().background;
    }
    let base = Hsla::from(rgb(NoticeTone::LiveGreen.border_hex(dark)));
    let alpha = match (level, dark) {
        (1, true) => 0.28,
        (1, false) => 0.22,
        (2, true) => 0.50,
        (2, false) => 0.44,
        (3, true) => 0.75,
        (3, false) => 0.70,
        _ => 1.0,
    };
    base.opacity(alpha)
}

fn heatmap_day_label(day: &WorkHeatmapDay) -> String {
    if day.total == 0 {
        format!("{} · No recorded activity", day.date_utc)
    } else {
        let ev = human_plural(day.total as usize, "event", "events");
        format!(
            "{} · {ev} (Colony: {} · Work ops: {})",
            day.date_utc, day.antseed_colony, day.other_work
        )
    }
}

fn empty_heatmap_28() -> WorkActivityHeatmapSnapshot {
    let today = chrono::Utc::now().date_naive();
    let days = (0..OVERVIEW_HEATMAP_DAYS)
        .rev()
        .map(|offset| WorkHeatmapDay {
            date_utc: (today - chrono::Duration::days(offset as i64))
                .format("%Y-%m-%d")
                .to_string(),
            ..Default::default()
        })
        .collect();
    WorkActivityHeatmapSnapshot {
        days,
        ..Default::default()
    }
}

impl WorkWorkbenchView {
    pub(crate) fn ensure_antseed_inputs_mounted(&mut self, w: &mut Window, cx: &mut Cx) {
        let st = &mut self.local.antseed_cockpit;
        if st.try_prompt_input.is_none() {
            st.try_prompt_input = Some(cx.new(|cx| {
                InputState::new(w, cx)
                    .placeholder("Ask the local Antseed buyer a quick test prompt…")
            }));
        }
        if st.colony_join_input.is_none() {
            st.colony_join_input = Some(cx.new(|cx| {
                InputState::new(w, cx).placeholder("Paste Colony Join flags or wss:// pool URL…")
            }));
        }
        if st.payout_wallet_input.is_none() {
            st.payout_wallet_input =
                Some(cx.new(|cx| {
                    InputState::new(w, cx).placeholder("0x… Base payout wallet address")
                }));
        }
        if st.ants_amount_input.is_none() {
            st.ants_amount_input = Some(
                cx.new(|cx| InputState::new(w, cx).placeholder("Amount (optional, e.g. 10.0)")),
            );
        }
    }

    pub(crate) fn refresh_antseed_runtime_async(
        &mut self,
        s: &AppSession,
        force: bool,
        probe_host: bool,
        cx: &mut Cx,
    ) {
        if !self.is_visible || s.locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let slot = &mut self.local.antseed_cockpit;
        if !force
            && (slot.runtime_slot.is_active()
                || slot
                    .runtime_checked_at
                    .is_some_and(|t| t.elapsed() < COCKPIT_TTL))
        {
            return;
        }
        let svc = self.service.clone();
        let gen_id = self.local.antseed_cockpit.runtime_slot.cancel();
        self.local.antseed_cockpit.runtime_slot.busy = true;
        let started = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.local.antseed_cockpit.runtime_slot.abort,
            move |this, cx| this.work_guard(gen_id, false, cx),
            move |flag| {
                if flag.load(Ordering::Acquire) {
                    return None;
                }
                Some(svc.antseed_sync_runtime_health(probe_host))
            },
            |this, out, cx| {
                this.local.antseed_cockpit.runtime_slot.finish();
                let Some(rt) = out.flatten() else {
                    return;
                };
                if let Some(code) = rt.colony.last_payout_code.clone() {
                    this.local.antseed_cockpit.last_payout_code = Some(code);
                }
                this.local.antseed_cockpit.runtime = LiveLoadState::Loaded(rt);
                this.local.antseed_cockpit.runtime_checked_at = Some(Instant::now());
                cx.notify();
            },
        );
        if !started {
            self.local.antseed_cockpit.runtime_slot.finish();
        }
    }

    pub(crate) fn load_antseed_wallet_async(&mut self, cx: &mut Cx) {
        let s = self.session.read(cx).clone();
        if !self.is_visible || s.locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let svc = self.service.clone();
        let gen_id = self.local.antseed_cockpit.wallet_slot.cancel();
        self.local.antseed_cockpit.wallet_slot.busy = true;
        let started = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.local.antseed_cockpit.wallet_slot.abort,
            move |this, cx| this.work_guard(gen_id, false, cx),
            move |flag| {
                if flag.load(Ordering::Acquire) {
                    return None;
                }
                Some(svc.antseed_read_desktop_wallet_status())
            },
            |this, out, cx| {
                this.local.antseed_cockpit.wallet_slot.finish();
                let Some(wallet) = out.flatten() else {
                    return;
                };
                this.local.antseed_cockpit.wallet = LiveLoadState::Loaded(wallet);
                cx.notify();
            },
        );
        if !started {
            self.local.antseed_cockpit.wallet_slot.finish();
        }
        cx.notify();
    }

    pub(crate) fn run_antseed_owner_action(&mut self, req: AntseedActionRequest, cx: &mut Cx) {
        let s = self.session.read(cx).clone();
        if !self.is_visible || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let svc = self.service.clone();
        let gen_id = self.local.antseed_cockpit.action_slot.cancel();
        self.local.antseed_cockpit.action_slot.busy = true;
        self.local.antseed_cockpit.action_note = Some((true, format!("Running {}…", req.action)));
        let started = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.local.antseed_cockpit.action_slot.abort,
            move |this, cx| this.work_guard(gen_id, false, cx),
            move |flag| {
                if flag.load(Ordering::Acquire) {
                    return None;
                }
                Some(svc.antseed_execute_owner_action(req))
            },
            move |this, out, cx| {
                this.local.antseed_cockpit.action_slot.finish();
                let Some(res) = out.flatten() else {
                    return;
                };
                match res {
                    Ok(AntseedActionOutcome {
                        summary,
                        detail,
                        payout_code,
                        ..
                    }) => {
                        let msg = match detail {
                            Some(d) if !d.is_empty() => format!("{summary} ({d})"),
                            _ => summary,
                        };
                        if let Some(code) = payout_code {
                            this.local.antseed_cockpit.last_payout_code = Some(code);
                        }
                        this.local.antseed_cockpit.action_note = Some((true, msg));
                    }
                    Err(err) => {
                        this.local.antseed_cockpit.action_note = Some((false, err));
                    }
                }
                this.refresh_antseed_runtime_async(&s, true, false, cx);
                this.refresh_antseed_cockpit_async(&s, true, cx);
                cx.notify();
            },
        );
        if !started {
            self.local.antseed_cockpit.action_slot.finish();
        }
        cx.notify();
    }

    pub(crate) fn run_antseed_try_ask(&mut self, cx: &mut Cx) {
        let s = self.session.read(cx).clone();
        if !self.is_visible || s.locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let prompt = self
            .local
            .antseed_cockpit
            .try_prompt_input
            .as_ref()
            .map(|inp| inp.read(cx).value().to_string())
            .unwrap_or_default();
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
        let svc = self.service.clone();
        let require_verifier = self.local.antseed_require_verifier;
        let gen_id = self.local.antseed_cockpit.try_ask_slot.cancel();
        self.local.antseed_cockpit.try_ask_slot.busy = true;
        self.local.antseed_cockpit.try_ask_outcome = None;
        let started = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.local.antseed_cockpit.try_ask_slot.abort,
            move |this, cx| this.work_guard(gen_id, false, cx),
            move |flag| {
                if flag.load(Ordering::Acquire) {
                    return None;
                }
                Some(svc.antseed_try_ask(&model, &prompt, require_verifier))
            },
            move |this, out, cx| {
                this.local.antseed_cockpit.try_ask_slot.finish();
                let Some(res) = out.flatten() else {
                    return;
                };
                match res {
                    Ok(outcome) => {
                        // Preserve user's draft prompt intact on errors (esp. VerifierMismatch).
                        if let AntseedTryAskOutcome::VerifierMismatch { ref pinned, .. } = outcome
                            && let Some(p) = pinned.clone()
                        {
                            this.local.antseed_confirming_repair = Some(p);
                        }
                        this.local.antseed_cockpit.try_ask_outcome = Some(outcome);
                    }
                    Err(detail) => {
                        this.local.antseed_cockpit.try_ask_outcome =
                            Some(AntseedTryAskOutcome::Failed { detail });
                        this.refresh_antseed_runtime_async(&s, true, false, cx);
                    }
                }
                cx.notify();
            },
        );
        if !started {
            self.local.antseed_cockpit.try_ask_slot.finish();
        }
        cx.notify();
    }

    pub(crate) fn apply_colony_join_input(&mut self, cx: &mut Cx) {
        let raw = self
            .local
            .antseed_cockpit
            .colony_join_input
            .as_ref()
            .map(|inp| inp.read(cx).value().to_string())
            .unwrap_or_default();
        let s = self.session.read(cx).clone();
        match self.service.antseed_colony_import_join(&raw) {
            Ok(plan) => {
                self.local.antseed_cockpit.action_note = Some((
                    true,
                    format!(
                        "Imported Colony join plan ({} · {}).",
                        plan.service,
                        ColonyPlan::normalized_pool_url(&plan.pool)
                    ),
                ));
                self.refresh_antseed_runtime_async(&s, true, false, cx);
            }
            Err(err) => {
                self.local.antseed_cockpit.action_note = Some((false, err));
            }
        }
        cx.notify();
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
            let content = cloak_core::storage::read_bounded_regular_file_if_present(
                &path,
                64 * 1024,
                "colony-join-file",
            );
            _ = weak.update(cx, |this, cx| {
                match content {
                    Ok(Some(bytes)) => {
                        let text = String::from_utf8_lossy(&bytes);
                        match this.service.antseed_colony_import_join(&text) {
                            Ok(plan) => {
                                this.local.antseed_cockpit.action_note = Some((
                                    true,
                                    format!(
                                        "Imported {} (service: {}).",
                                        path.file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_else(|| "Join file".into()),
                                        plan.service
                                    ),
                                ));
                                this.refresh_antseed_runtime_async(&s, true, false, cx);
                            }
                            Err(err) => {
                                this.local.antseed_cockpit.action_note = Some((false, err));
                            }
                        }
                    }
                    Ok(None) => {
                        this.local.antseed_cockpit.action_note =
                            Some((false, "Selected Join file no longer exists.".into()));
                    }
                    Err(e) => {
                        this.local.antseed_cockpit.action_note =
                            Some((false, format!("Could not read Join file: {e}")));
                    }
                }
                cx.notify();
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
            Err(err) => {
                self.local.antseed_cockpit.action_note = Some((false, err));
            }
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
        if !self.is_visible || s.locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let slot = &mut self.local.antseed_cockpit;
        if !force
            && (slot.ledger_slot.is_active()
                || slot
                    .ledger_checked_at
                    .is_some_and(|t| t.elapsed() < COCKPIT_TTL))
        {
            return;
        }
        let Some(dir) = self.data_dir() else {
            return;
        };
        let gen_id = self.local.antseed_cockpit.ledger_slot.cancel();
        self.local.antseed_cockpit.ledger_slot.busy = true;
        let started = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.local.antseed_cockpit.ledger_slot.abort,
            move |this, cx| this.work_guard(gen_id, false, cx),
            move |flag| {
                if flag.load(Ordering::Acquire) {
                    return None;
                }
                Some(read_antseed_colony_ledger_readonly(&dir))
            },
            |this, out, cx| {
                this.local.antseed_cockpit.ledger_slot.finish();
                let Some(res) = out.flatten() else {
                    return;
                };
                this.local.antseed_cockpit.ledger = match res {
                    Ok(ledger) => LiveLoadState::Loaded(ledger),
                    Err(reason) => LiveLoadState::Error { reason },
                };
                this.local.antseed_cockpit.ledger_checked_at = Some(Instant::now());
                cx.notify();
            },
        );
        if !started {
            self.local.antseed_cockpit.ledger_slot.finish();
        }
    }

    pub(crate) fn refresh_overview_heatmap_async(
        &mut self,
        s: &AppSession,
        force: bool,
        cx: &mut Cx,
    ) {
        if !self.is_visible || s.locked || self.break_ui_mode(cx) != BreakUiMode::Normal {
            return;
        }
        let slot = &mut self.local.antseed_cockpit;
        if !force
            && (slot.heatmap_slot.is_active()
                || slot
                    .heatmap_checked_at
                    .is_some_and(|t| t.elapsed() < COCKPIT_TTL))
        {
            return;
        }
        let Some(dir) = self.data_dir() else {
            return;
        };
        let gen_id = self.local.antseed_cockpit.heatmap_slot.cancel();
        self.local.antseed_cockpit.heatmap_slot.busy = true;
        let started = spawn_blocking_guarded(
            self,
            cx,
            &self.service,
            &self.local.antseed_cockpit.heatmap_slot.abort,
            move |this, cx| this.work_guard(gen_id, false, cx),
            move |flag| {
                if flag.load(Ordering::Acquire) {
                    return None;
                }
                Some(read_work_activity_heatmap_readonly(
                    &dir,
                    chrono::Utc::now(),
                    OVERVIEW_HEATMAP_DAYS,
                ))
            },
            |this, out, cx| {
                this.local.antseed_cockpit.heatmap_slot.finish();
                let Some(snap) = out.flatten() else {
                    return;
                };
                this.local.antseed_cockpit.heatmap = LiveLoadState::Loaded(snap);
                this.local.antseed_cockpit.heatmap_checked_at = Some(Instant::now());
                cx.notify();
            },
        );
        if !started {
            self.local.antseed_cockpit.heatmap_slot.finish();
        }
    }

    fn navigate_from_antseed(&mut self, target: CloakDestination, w: &mut Window, cx: &mut Cx) {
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
                );
            });
        }
    }

    fn effective_antseed_ledger(&self, s: &AppSession, cx: &App) -> AntseedColonyLedgerFile {
        if let Some(preview) = preview_colony_ledger(self.break_ui_mode(cx)) {
            return preview;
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

    fn desktop_wallet_position_count(&self, s: &AppSession, cx: &App) -> usize {
        if s.locked {
            return 0;
        }
        self.workspace
            .read_with(cx, |ws, cx| ws.funds.read(cx).positions.len())
            .unwrap_or(0)
    }

    pub(crate) fn render_overview_heatmap(&self, s: &AppSession, cx: &mut Cx) -> AnyElement {
        let dark = cx.theme().is_dark();
        let caps = self.service.platform_capabilities();
        let mac_si = is_apple_silicon_host(&caps);
        let mode = self.break_ui_mode(cx);
        let map = preview_overview_heatmap(mode).unwrap_or_else(|| {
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
        let ant_live = self.is_work_tab_live_running(WorkTabId::Antseed, s, cx);
        let db_live = self.is_work_tab_live_running(WorkTabId::Darkbloom, s, cx);
        let mal_live = self.is_work_tab_live_running(WorkTabId::Malibu, s, cx);
        let live_count = usize::from(ant_live) + usize::from(db_live) + usize::from(mal_live);

        let fleet_tile = |id: &'static str,
                          name: &'static str,
                          running: bool,
                          state_text: &'static str,
                          tab: WorkTabId,
                          cx: &mut Cx| {
            let tone = if running {
                NoticeTone::LiveGreen
            } else {
                NoticeTone::Neutral
            };
            let cb = cx.listener(move |this, _, w, cx| this.select_tab(tab, w, cx));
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
                        .child(status_dot(tone, 7.0, cx))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().text_xs().font_medium().truncate().child(name))
                                .child(quiet_value(state_text, cx)),
                        ),
                )
                .child(act_btn(id, "Open", Btn::Ghost, cb))
        };

        let net_ok = self.is_network_allowed(s);
        let ant_state = pick(
            ant_live,
            "Serving (Colony)",
            pick(net_ok, "Colony standby", "Paused by posture"),
        );
        let db_state = pick(
            db_live,
            "Serving",
            pick(mac_si, "Host standby", "macOS Apple Silicon only"),
        );
        let mal_state = pick(
            mal_live,
            "Host running",
            pick(mac_si, "Client & host standby", "3-OS client ready"),
        );

        let fleet_row = h_flex()
            .id("work-overview-serving-fleet")
            .w_full()
            .min_w_0()
            .gap_2()
            .flex_wrap()
            .child(fleet_tile(
                "work-fleet-open-antseed",
                "Antseed Colony",
                ant_live,
                ant_state,
                WorkTabId::Antseed,
                cx,
            ))
            .child(fleet_tile(
                "work-fleet-open-darkbloom",
                "Darkbloom",
                db_live,
                db_state,
                WorkTabId::Darkbloom,
                cx,
            ))
            .child(fleet_tile(
                "work-fleet-open-malibu",
                "Malibu",
                mal_live,
                mal_state,
                WorkTabId::Malibu,
                cx,
            ));

        let week_labels = ["3w ago", "2w ago", "Last wk", "This wk"];
        let mut grid_rows = Vec::with_capacity(4);
        for (week_idx, chunk) in map.days.chunks(7).enumerate() {
            let label = week_labels.get(week_idx).copied().unwrap_or("");
            let cells = chunk.iter().enumerate().map(|(day_idx, day)| {
                let ix = week_idx * 7 + day_idx;
                let tip = heatmap_day_label(day);
                let tip_tt = tip.clone();
                div()
                    .id(format!("work-heatmap-day-{ix}"))
                    .flex_1()
                    .h(px(16.))
                    .min_w(px(14.))
                    .rounded(px(3.))
                    .bg(heatmap_cell_bg(day.level, dark, cx))
                    .border_1()
                    .border_color(cx.theme().border)
                    .role(Role::Status)
                    .aria_label(tip)
                    .tooltip(move |window, cx| Tooltip::new(tip_tt.clone()).build(window, cx))
                    .test_support()
            });
            grid_rows.push(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .w(px(48.))
                            .flex_shrink_0()
                            .child(quiet_value(label, cx)),
                    )
                    .children(cells),
            );
        }

        let summary_text = if s.locked {
            "Unlock Cloak to inspect durable activity.".to_owned()
        } else if map.total_events == 0 {
            format!("0 recorded events · Live engines: {live_count}/3")
        } else {
            format!(
                "{} active · {} total (Colony: {} · Other Work: {}) · Live: {live_count}/3",
                human_plural(map.active_days, "day", "days"),
                format_thousands(u64::from(map.total_events)),
                format_thousands(u64::from(map.antseed_colony_events)),
                format_thousands(u64::from(map.other_work_events)),
            )
        };

        let legend = h_flex()
            .gap_1()
            .items_center()
            .flex_shrink_0()
            .child(quiet_value("Less", cx))
            .children((0u8..=4).map(|lvl| {
                div()
                    .size(px(10.))
                    .rounded(px(2.))
                    .bg(heatmap_cell_bg(lvl, dark, cx))
                    .border_1()
                    .border_color(cx.theme().border)
            }))
            .child(quiet_value("More", cx));

        let foot_note = if map.total_events == 0 {
            "Activity populates from durable Colony serving and Work logs (zero fabricated counts)."
        } else {
            "28-day UTC utilization across Antseed Colony, Darkbloom, Malibu, Pearl, Arkhai, POIDH, IMD, and Bio."
        };

        card_box("work-overview-heatmap", cx)
            .role(Role::Region)
            .aria_label("Serving Fleet & 28-Day Activity")
            .child(
                wrap_bar()
                    .justify_between()
                    .child(section_sub(
                        "Serving Fleet & 28-Day Activity",
                        summary_text,
                        cx,
                    ))
                    .child(legend),
            )
            .child(fleet_row)
            .child(
                v_flex()
                    .id("work-overview-heatmap-grid")
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .children(grid_rows),
            )
            .child(quiet_value(foot_note, cx))
            .test_support()
            .into_any_element()
    }

    pub(crate) fn render_antseed_cockpit(&self, s: &AppSession, cx: &mut Cx) -> Div {
        let (nav, hro) = (self.antseed_nav(), self.read_only_antseed_health(s));
        let ledger = self.effective_antseed_ledger(s, cx);
        let h = &hro.health;
        let net_ok = self.is_network_allowed(s);
        let dis = !net_ok || s.locked;
        let (posture_val, posture_sub) = serving_posture_summary(&hro, net_ok, s.locked);
        let (ver_val, ver_sub) =
            verifier_cockpit_summary(hro.verifier.as_ref(), self.local.antseed_require_verifier);

        let installed_local = self
            .host_readonly
            .read(cx)
            .host
            .local_models
            .iter()
            .filter(|m| m.installed)
            .count();
        let active_sessions = ledger.sessions.len();
        let models_val = if active_sessions > 0 {
            human_plural(active_sessions, "active session", "active sessions")
        } else {
            format!("{} local · {} ready", h.local_model_count, installed_local)
        };
        let lease_sub = h
            .colony_memory_lease_bytes
            .or_else(|| ledger.sessions.first().and_then(|s| s.memory_lease_bytes))
            .map(|b| format!("{} MemoryGovernor lease", format_bytes(b)))
            .unwrap_or_else(|| "No active MemoryGovernor lease".into());

        let wallet_positions = self.desktop_wallet_position_count(s, cx);
        let (wallet_val, wallet_sub) = if s.locked {
            (
                "Locked".into(),
                "Unlock to inspect settlement ledger".into(),
            )
        } else if ledger.ledger_present {
            let settled = format_usd_micros(ledger.settlement.settled_claimable_micro_usd);
            let today = format_usd_micros(ledger.settlement.pool_est_today_micro_usd);
            let linked = ledger
                .settlement
                .short_payout_wallet()
                .map(|w| format!("Payout {w}"))
                .unwrap_or_else(|| "Payout unlinked".into());
            (
                format!("{settled} USDC"),
                format!("Claimable · Est. today {today} · {linked}"),
            )
        } else {
            let desktop_note = if wallet_positions > 0 {
                format!(
                    "{} in Private Funds · Durable ledger separate from UI receipts",
                    human_plural(wallet_positions, "wallet position", "wallet positions")
                )
            } else {
                "Durable settlement ledger · Separate from UI receipts".into()
            };
            ("$0.00 USDC".into(), desktop_note)
        };

        let metrics = metrics_rows(
            [
                ("Serving Posture", posture_val.to_owned(), posture_sub),
                ("Pinned Verifier", ver_val.to_owned(), ver_sub),
                ("Colony & Models", models_val, lease_sub),
                ("Wallet & Settlement", wallet_val, wallet_sub),
            ],
            cx,
        );

        let handoff_bar = self.render_antseed_desktop_handoffs(
            &hro,
            installed_local,
            wallet_positions,
            s.locked,
            cx,
        );

        use AntseedSubTab as Tab;
        let active = nav.active_sub_tab;
        let sub_body = match active {
            Tab::Colony => self.render_antseed_colony_tab(&hro, &ledger, dis, cx),
            Tab::Network => self.render_antseed_network_tab(s, &nav, cx),
            Tab::Use => self.render_antseed_use_cockpit_tab(
                &nav,
                hro.buyer_loopback_url.clone(),
                hro.verifier.clone(),
                dis,
                cx,
            ),
            Tab::Serve => self.render_antseed_serve_tab(&hro, dis, cx),
            Tab::Ants => self.render_antseed_ants_tab(&hro, &ledger, dis, cx),
        };

        let rt = ANTSEED_MCP_READ_TOOLS.join(", ");
        let pt = ANTSEED_MCP_PROPOSE_TOOLS.join(", ");
        let hdr_s =
            format!("Serve local inference with Antseed Colony · Read: {rt} · Approval: {pt}");
        let wt = cx.weak_entity();
        let on_tab = move |tab, w: &mut Window, cx: &mut App| {
            _ = wt.update(cx, |this, cx| this.set_antseed_sub_tab(tab, w, cx))
        };
        let tabs = choice_strip("antseed-tab", Tab::ITEMS, active, on_tab);
        let il = pick(h.tool_installed, "Installed", "Not installed");
        let run_s = format!(
            "Colony: {} · Buyer: {} · Seller: {} · Yield: {}",
            h.colony_phase, h.buyer_state, h.seller_state, h.serving_yield_state
        );
        let hr = [
            ("Plane-A Operational Health (Read-Only)", run_s, il),
            (
                "Honest Serving & Privacy Boundary",
                "Colony uses P-256 E2EE to your local engine (no GPU TEE witness); buyer requests pass through Privacy Shield.".into(),
                "Plane-A isolated",
            ),
        ];
        let show_funds = matches!(active, Tab::Colony | Tab::Ants);
        col()
            .child(section_sub(
                "Antseed · Serving Inference with Colony",
                hdr_s,
                cx,
            ))
            .when_some(hro.error.clone(), |el, e| {
                el.child(banner(NoticeTone::Neutral, "Antseed health readout", e, cx))
            })
            .child(
                div()
                    .id("antseed-cockpit-metrics")
                    .w_full()
                    .role(Role::Region)
                    .aria_label("Antseed Serving Cockpit Metrics")
                    .child(metrics)
                    .test_support(),
            )
            .child(handoff_bar)
            .child(tabs)
            .child(sub_body)
            .when(show_funds, |el| {
                let cb = cx.listener(|t, _, w, cx| {
                    t.navigate_from_antseed(
                        CloakDestination::PrivateFunds {
                            sub: PrivateFundsSubRoute::Overview,
                        },
                        w,
                        cx,
                    )
                });
                el.child(act_btn("antseed-funds", "Private Funds…", Btn::Ghost, cb))
            })
            .child(kv_group("antseed-health-group", hr, cx))
    }

    fn render_antseed_desktop_handoffs(
        &self,
        hro: &AntseedHealthReadout,
        installed_local: usize,
        wallet_positions: usize,
        locked: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let on_models = cx.listener(|t, _, w, cx| t.open_local_models_from_antseed(w, cx));
        let on_agent = cx.listener(|t, _, w, cx| {
            t.navigate_from_antseed(
                CloakDestination::Apps {
                    sub: AppsSubRoute::AgentHome,
                },
                w,
                cx,
            )
        });
        let on_wallet = cx.listener(|t, _, w, cx| {
            t.navigate_from_antseed(
                CloakDestination::PrivateFunds {
                    sub: PrivateFundsSubRoute::Overview,
                },
                w,
                cx,
            )
        });
        let on_chat = cx.listener(|t, _, w, cx| {
            t.navigate_from_antseed(CloakDestination::Chat { item_id: None }, w, cx)
        });

        let agent_label = if hro.pending_proposals > 0 {
            format!("Agent Home ({} pending)", hro.pending_proposals)
        } else {
            "Agent Home".into()
        };
        let models_label = if installed_local > 0 {
            format!("Local Models ({installed_local})")
        } else {
            "Local Models".into()
        };
        let wallet_label = if !locked && wallet_positions > 0 {
            format!("Desktop Wallet ({wallet_positions})")
        } else {
            "Desktop Wallet".into()
        };
        let actions = row_wrap()
            .child(act_btn(
                "antseed-handoff-models",
                models_label,
                Btn::Ghost,
                on_models,
            ))
            .child(act_btn(
                "antseed-handoff-agent",
                agent_label,
                Btn::Ghost,
                on_agent,
            ))
            .child(act_btn(
                "antseed-handoff-wallet",
                wallet_label,
                Btn::Ghost,
                on_wallet,
            ))
            .child(act_btn(
                "antseed-handoff-chat",
                "Test in Chat",
                Btn::Ghost,
                on_chat,
            ));

        card_box("antseed-desktop-handoffs", cx)
            .role(Role::Region)
            .aria_label("Antseed Desktop Runtime Handoffs")
            .child(
                wrap_bar()
                    .justify_between()
                    .child(section_sub(
                        "Desktop Runtime Handoffs",
                        "Reuse downloaded local weights, review agent proposals, or reconcile Base USDC.",
                        cx,
                    ))
                    .child(actions),
            )
            .test_support()
            .into_any_element()
    }

    fn antseed_local_models_row(&self, cx: &mut Cx) -> AnyElement {
        let models = &self.host_readonly.read(cx).host.local_models;
        let names: Vec<_> = models
            .iter()
            .filter(|m| m.installed)
            .take(2)
            .map(|m| m.display_name.as_str())
            .collect();
        let reuse = if names.is_empty() {
            "Download or start a local engine in Local → Models to serve Colony.".into()
        } else {
            format!(
                "Ready for zero-download Colony reuse · {}",
                names.join(", ")
            )
        };
        let cb = cx.listener(|this, _, w, cx| this.open_local_models_from_antseed(w, cx));
        let b = (
            "antseed-open-local-models",
            "Open Local → Models",
            Btn::Ghost,
            false,
        );
        action_row("Local Models", reuse, b, cb, cx)
    }

    fn render_antseed_colony_tab(
        &self,
        hro: &AntseedHealthReadout,
        ledger: &AntseedColonyLedgerFile,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let h = &hro.health;
        let rt = self.local.antseed_cockpit.runtime.loaded();
        let is_macos = self.service.platform_capabilities().os == "macos";
        let action_busy = self.local.antseed_cockpit.action_slot.is_active();
        let col_snap = rt.map(|r| &r.colony);
        let phase = col_snap
            .map(|c| c.phase.as_str())
            .unwrap_or(h.colony_phase.as_str());
        let status = if is_macos {
            col_snap
                .map(|c| c.phase.replace('_', " "))
                .or_else(|| hro.colony_status.as_deref().map(|s| s.replace('_', " ")))
                .unwrap_or_else(|| "Idle".into())
        } else {
            "Gated pending sandbox confinement & drain-stop".into()
        };
        let power = pick(h.host_on_battery, "On battery", "Plugged in");
        let heat = pick(h.host_high_thermal, "Running hot", "Normal temperature");
        let plan_ready = col_snap.map_or(h.colony_plan_ready, |c| c.plan_ready);
        let plan_lbl = pick(plan_ready, "Plan ready", "Plan incomplete");
        let memory = col_snap
            .and_then(|c| c.memory_lease_bytes)
            .or(h.colony_memory_lease_bytes)
            .map(format_bytes)
            .unwrap_or_else(|| "No active lease".into());
        let suffix = hro
            .colony_step
            .as_deref()
            .filter(|_| is_macos)
            .map(|step| format!(" {step}"))
            .unwrap_or_default();
        let host = format!(
            "{power} · {heat} · Memory {memory} · {plan_lbl} · {} local · {} downloaded.{suffix}",
            h.local_model_count, h.downloaded_cloak_model_count
        );
        let mut rows = vec![kv_sub("Colony Serving Readiness", host, status, cx)];
        let warn = |text| banner(NoticeTone::SecurityOrange, "Colony", text, cx);
        if let Some((ok, msg)) = self.local.antseed_cockpit.action_note.as_ref() {
            let tone = if *ok {
                NoticeTone::InfoBlue
            } else {
                NoticeTone::ErrorRed
            };
            rows.push(notice_banner(tone, msg.clone(), None, cx).into_any_element());
        }
        if let Some(msg) = col_snap.and_then(|c| c.last_message.as_ref()) {
            rows.push(kv_sub(
                "Live Worker Status",
                msg.clone(),
                phase.to_owned(),
                cx,
            ));
        }
        if h.external_colony_running {
            rows.push(
                warn("Quit the standalone Antseed Colony app before starting Cloak’s built-in worker.")
                    .into_any_element(),
            );
        }
        if h.colony_free_limit_needed || col_snap.is_some_and(|c| c.free_limit_needed) {
            rows.push(warn("Set Free requests/hr above 0 for the Free pool.").into_any_element());
        }

        // Pure-data Join `.command` file import or flag paste
        let plan = col_snap.map(|c| &c.plan);
        let plan_summary = match plan {
            Some(p) if !p.pool.trim().is_empty() => format!(
                "Pool {} · Service {} · Local {} ({}) · Free {}/hr",
                end_truncate(p.pool.trim(), 36),
                if p.service.trim().is_empty() { "unset" } else { p.service.trim() },
                if p.model_id.trim().is_empty() { "unset" } else { p.model_id.trim() },
                if p.local_base_url.trim().is_empty() {
                    "no loopback URL"
                } else {
                    p.local_base_url.trim()
                },
                p.free_per_hour
            ),
            _ => "Import a Colony Join (.command) file or paste flags below (pure-data parser; never executes shell code).".into(),
        };
        let pick_cb = cx.listener(|t, _, _, cx| t.pick_colony_join_file(cx));
        rows.push(action_row(
            "Colony Join Plan",
            plan_summary,
            (
                "antseed-colony-pick-join",
                "Import .command File…",
                Btn::Ghost,
                dis || action_busy,
            ),
            pick_cb,
            cx,
        ));
        if let Some(inp) = self.local.antseed_cockpit.colony_join_input.as_ref() {
            let apply_cb = cx.listener(|t, _, _, cx| t.apply_colony_join_input(cx));
            rows.push(
                wrap_bar()
                    .gap_1p5()
                    .child(
                        Input::new(inp)
                            .id("antseed-colony-join-input")
                            .flex_1()
                            .min_w(px(180.)),
                    )
                    .child(btn(
                        "antseed-colony-apply-join",
                        "Apply Join Flags",
                        Btn::Ghost,
                        dis || action_busy,
                        apply_cb,
                    ))
                    .into_any_element(),
            );
        }

        // Quick local model binding (zero extra download) + Free requests/hr selector
        let first_installed = self
            .host_readonly
            .read(cx)
            .host
            .local_models
            .iter()
            .find(|m| m.installed)
            .map(|m| m.id.clone());
        let bind_model_id = first_installed.unwrap_or_else(|| "qwen3.5-9b".into());
        let bind_label = format!("Use Local ({})", end_truncate(&bind_model_id, 24));
        let bind_id = bind_model_id.clone();
        let bind_cb = cx.listener(move |t, _, _, cx| {
            let id = bind_id.clone();
            t.update_colony_plan_quick(
                move |p| {
                    if p.local_base_url.trim().is_empty() {
                        p.local_base_url = "http://127.0.0.1:11434".into();
                    }
                    p.model_id = id;
                },
                cx,
            );
        });
        let cur_free = plan.map_or(0, |p| p.free_per_hour);
        let free_bar = wrap_bar()
            .gap_1()
            .child(btn(
                "antseed-colony-bind-local",
                bind_label,
                Btn::Ghost,
                dis || action_busy,
                bind_cb,
            ))
            .children([0u32, 10, 30, 60].into_iter().map(|rate| {
                let active = cur_free == rate;
                let cb = cx.listener(move |t, _, _, cx| {
                    t.update_colony_plan_quick(|p| p.free_per_hour = rate, cx);
                });
                btn(
                    format!("antseed-colony-free-{rate}"),
                    format!("Free {rate}/hr"),
                    if active { Btn::Primary } else { Btn::Ghost },
                    dis || action_busy,
                    cb,
                )
            }));
        rows.push(row_sub(
            "Local Model & Free Quota",
            "Reuse a running loopback local engine (zero extra download) and set hourly free-pool allowance.",
            free_bar,
            cx,
        ));

        // Direct native Rust Colony start / pause / resume / stop controls
        let is_running = matches!(
            phase,
            "connecting" | "waiting" | "sharing" | "paused" | "retrying"
        );
        let unsafe_start = !is_macos || h.external_colony_running || h.host_high_thermal;
        let ctrl_bar = if is_running {
            let pause_or_resume = if phase == "paused" {
                let cb = cx.listener(|t, _, _, cx| {
                    t.run_antseed_owner_action(
                        AntseedActionRequest {
                            action: "colony_resume".into(),
                            ..Default::default()
                        },
                        cx,
                    );
                });
                btn(
                    "antseed-colony-resume",
                    "Resume Colony",
                    Btn::Primary,
                    dis || action_busy,
                    cb,
                )
            } else {
                let cb = cx.listener(|t, _, _, cx| {
                    t.run_antseed_owner_action(
                        AntseedActionRequest {
                            action: "colony_pause".into(),
                            ..Default::default()
                        },
                        cx,
                    );
                });
                btn(
                    "antseed-colony-pause",
                    "Pause Colony",
                    Btn::Ghost,
                    action_busy,
                    cb,
                )
            };
            let stop_cb = cx.listener(|t, _, _, cx| {
                t.run_antseed_owner_action(
                    AntseedActionRequest {
                        action: "colony_stop".into(),
                        ..Default::default()
                    },
                    cx,
                );
            });
            btn_pair(
                pause_or_resume,
                btn(
                    "antseed-colony-stop",
                    "Stop Colony",
                    Btn::Ghost,
                    action_busy,
                    stop_cb,
                ),
            )
            .into_any_element()
        } else {
            let start_cb = cx.listener(|t, _, _, cx| {
                t.run_antseed_owner_action(
                    AntseedActionRequest {
                        action: "colony_start_paid".into(),
                        ..Default::default()
                    },
                    cx,
                );
            });
            btn(
                "antseed-colony-start-live",
                "Start Colony (E2EE v3)",
                Btn::Primary,
                dis || action_busy || unsafe_start || !plan_ready,
                start_cb,
            )
            .into_any_element()
        };
        rows.push(row_sub(
            "Built-In Pure-Rust Colony Worker",
            "Acquires a checkpointable MemoryGovernor lease and serves P-256 E2EE v3 requests directly.",
            ctrl_bar,
            cx,
        ));

        if ledger.sessions.is_empty() {
            rows.push(kv_sub(
                "Active Colony Sessions",
                "No active Colony sessions recorded yet. Start a downloaded local model or join a pool to serve inference.",
                "Idle",
                cx,
            ));
        } else {
            for sess in ledger.sessions.iter().take(4) {
                rows.push(render_colony_session_row(sess, cx));
            }
        }

        let st = &ledger.settlement;
        let settled_str = format_usd_micros(st.settled_claimable_micro_usd);
        let pending_str = format_usd_micros(st.pending_channel_micro_usd);
        let est_today = format_usd_micros(st.pool_est_today_micro_usd);
        let est_7d = format_usd_micros(st.pool_est_7d_micro_usd);
        let est_all = format_usd_micros(st.pool_est_total_micro_usd);
        let contract = pick(
            st.pool_contract_verified || col_snap.is_some_and(|c| c.pool_contract_verified),
            "Verified pool contract",
            "Unverified pool",
        );
        let payout_note = st
            .short_payout_wallet()
            .map(|w| format!("Linked payout {w}"))
            .unwrap_or_else(|| "No payout wallet linked yet".into());
        let chain = st.chain_label();
        let settlement_detail = format!(
            "Claimable {settled_str} · Pending channel {pending_str} · \
             Pool estimates (informational): today {est_today}, 7d {est_7d}, \
             all-time {est_all}. {contract} on {chain} · {payout_note}. \
             Separate from UI receipts."
        );
        rows.push(kv_sub(
            "Durable Earnings & Settlement",
            settlement_detail,
            format!("{settled_str} USDC"),
            cx,
        ));

        if let Some(inp) = self.local.antseed_cockpit.payout_wallet_input.as_ref() {
            let link_cb = cx.listener(|t, _, _, cx| {
                let wallet = t
                    .local
                    .antseed_cockpit
                    .payout_wallet_input
                    .as_ref()
                    .map(|i| i.read(cx).value().to_string())
                    .unwrap_or_default();
                t.run_antseed_owner_action(
                    AntseedActionRequest {
                        action: "colony_link_payout".into(),
                        payout_wallet: Some(wallet),
                        ..Default::default()
                    },
                    cx,
                );
            });
            rows.push(
                wrap_bar()
                    .gap_1p5()
                    .child(
                        Input::new(inp)
                            .id("antseed-colony-payout-input")
                            .flex_1()
                            .min_w(px(180.)),
                    )
                    .child(btn(
                        "antseed-colony-sign-payout",
                        "Sign Payout Link…",
                        Btn::Ghost,
                        dis || action_busy,
                        link_cb,
                    ))
                    .into_any_element(),
            );
        }
        if let Some(code) = self.local.antseed_cockpit.last_payout_code.as_ref() {
            let code_copy = code.clone();
            let copy_cb = cx.listener(move |t, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(code_copy.clone()));
                t.local.antseed_cockpit.action_note =
                    Some((true, "Copied antseed-link payout code to clipboard.".into()));
                cx.notify();
            });
            rows.push(action_row(
                "Signed Payout Link Code",
                end_truncate(code, 54),
                ("antseed-colony-copy-payout", "Copy Code", Btn::Ghost, false),
                copy_cb,
                cx,
            ));
        }

        rows.push(self.antseed_local_models_row(cx));
        let (verb, act) = match phase {
            "sharing" => ("Pause", "colony_pause"),
            "paused" => ("Resume", "colony_resume"),
            _ => ("Start", "colony_start_paid"),
        };
        let blocked = dis || (act != "colony_pause" && unsafe_start);
        let label = format!("Propose Colony {verb}…");
        let title = format!("{verb} Antseed Colony Serving");
        let action = (
            "antseed-propose-colony",
            label.as_str(),
            act,
            title.as_str(),
        );
        let detail = hro.colony_attestation.clone().filter(|_| is_macos);
        rows.push(self.antseed_proposal_row(action, detail, blocked, cx));
        grouped_rows("antseed-colony-group", rows, cx)
            .test_support()
            .into_any_element()
    }

    fn render_antseed_use_cockpit_tab(
        &self,
        nav: &AntseedProjectNav,
        url: String,
        verifier: Option<AntseedVerifierStatus>,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let rt = self.local.antseed_cockpit.runtime.loaded();
        let action_busy = self.local.antseed_cockpit.action_slot.is_active();
        let try_busy = self.local.antseed_cockpit.try_ask_slot.is_active();
        let probe_state = &self.local.antseed_cockpit.buyer_probe;
        let result = match probe_state {
            LiveLoadState::Loaded(AntseedBuyerProbeOutcome::Ready {
                model_count,
                model_ids,
            }) => {
                let count = human_plural(*model_count, "model discovered", "models discovered");
                if model_ids.is_empty() {
                    count
                } else {
                    format!("{count} · {}", end_truncate(&model_ids.join(", "), 48))
                }
            }
            LiveLoadState::Loaded(AntseedBuyerProbeOutcome::VerifierMismatch {
                detail, ..
            }) => detail.clone(),
            LiveLoadState::Loaded(AntseedBuyerProbeOutcome::VerificationFailed { detail }) => {
                detail.clone()
            }
            LiveLoadState::Loaded(AntseedBuyerProbeOutcome::Offline { reason }) => reason.clone(),
            LiveLoadState::Error { reason } => reason.clone(),
            LiveLoadState::NotLoaded => "Local buyer proxy (127.0.0.1:8377)".into(),
        };
        let disabled = dis || self.refresh_busy || action_busy;
        let check = ("antseed-check-buyer", "Check Buyer", Btn::Ghost, disabled);
        let mut rows = vec![v_row_btn(url, result, check, Self::probe_antseed_buyer, cx)];

        // Guided CLI / Node.js 20+ setup banner when missing or outdated
        if let Some(runtime) = rt
            && (!runtime.cli.cli_installed
                || !runtime.cli.node_meets_minimum
                || !runtime.cli.cli_meets_minimum)
        {
            let node_s = runtime.cli.node_version.as_deref().unwrap_or("missing");
            let cli_s = runtime.cli.cli_version.as_deref().unwrap_or("missing");
            let body = format!(
                "Node.js: {node_s} (20+ required) · @antseed/cli: {cli_s} (0.1.278+ required). {}",
                runtime.cli.install_hint
            );
            rows.push(
                banner(
                    NoticeTone::InfoBlue,
                    "Install @antseed/cli for P2P Buyer",
                    body,
                    cx,
                )
                .into_any_element(),
            );
        }

        if let Some((ok, msg)) = self.local.antseed_cockpit.action_note.as_ref() {
            let tone = if *ok {
                NoticeTone::InfoBlue
            } else {
                NoticeTone::ErrorRed
            };
            rows.push(notice_banner(tone, msg.clone(), None, cx).into_any_element());
        }

        if let LiveLoadState::Loaded(AntseedBuyerProbeOutcome::VerificationFailed { detail }) =
            probe_state
        {
            rows.push(
                banner(
                    NoticeTone::SecurityOrange,
                    "Seller verification failed",
                    format!("{detail} The local buyer is reachable; pick another verified seller."),
                    cx,
                )
                .into_any_element(),
            );
        }

        let req_v = self.local.antseed_require_verifier;
        let (_, v_summary) = verifier_cockpit_summary(verifier.as_ref(), req_v);
        let toggle_v = |view: &mut Self, cx: &mut Cx| {
            view.local.antseed_require_verifier = !view.local.antseed_require_verifier;
            if view.local.antseed_require_verifier {
                let s = view.session.read(cx).clone();
                view.refresh_antseed_runtime_async(&s, true, false, cx);
            }
            cx.notify();
        };
        let v_btn = v_toggle(
            "antseed-require-verifier",
            pick(
                req_v,
                "Verification: Required",
                "Verification: Antseed settings",
            ),
            req_v,
            toggle_v,
            cx,
        )
        .disabled(try_busy || action_busy);
        rows.push(row_sub("Peer Verification", v_summary, v_btn, cx));

        // Direct owned Buyer Start / Stop controls
        let buyer_owned = rt.is_some_and(|r| r.buyer_owned);
        let verified_launch = rt.is_some_and(|r| r.buyer_owned && r.buyer_require_verifier);
        let needs_verification = req_v && !verified_launch;
        let buyer_status = if verified_launch {
            "Managed buyer started with verification required.".into()
        } else if needs_verification && buyer_owned {
            "Restart with verification to send. Your draft stays here.".into()
        } else if needs_verification {
            "Stop any external buyer, then start a managed buyer with verification. Your draft stays here.".into()
        } else {
            let state = rt.map_or("unknown", |r| r.buyer_state.as_str());
            format!("State: {state} · Requires OS owner approval to launch.")
        };
        let mut buyer_ctrl = row_wrap();
        if buyer_owned {
            let stop_cb = cx.listener(|t, _, _, cx| {
                t.run_antseed_owner_action(
                    AntseedActionRequest {
                        action: "buyer_stop".into(),
                        ..Default::default()
                    },
                    cx,
                );
            });
            buyer_ctrl = buyer_ctrl.child(btn(
                "antseed-buyer-stop-live",
                "Stop Buyer",
                Btn::Ghost,
                action_busy,
                stop_cb,
            ));
        }
        if !buyer_owned || needs_verification {
            let start_cb = cx.listener(move |t, _, _, cx| {
                t.run_antseed_owner_action(
                    AntseedActionRequest {
                        action: "buyer_start".into(),
                        require_verifier: req_v,
                        ..Default::default()
                    },
                    cx,
                );
            });
            buyer_ctrl = buyer_ctrl.child(btn(
                "antseed-buyer-start-live",
                if buyer_owned {
                    "Restart with verification"
                } else if req_v {
                    "Start with verification"
                } else {
                    "Start Buyer"
                },
                Btn::Primary,
                disabled || try_busy,
                start_cb,
            ));
        }
        rows.push(row_sub("Local Buyer Process", buyer_status, buyer_ctrl, cx));

        let probe_mismatch_pin = match probe_state {
            LiveLoadState::Loaded(AntseedBuyerProbeOutcome::VerifierMismatch {
                pinned, ..
            }) => pinned.clone(),
            _ => None,
        };
        let probe_is_mismatch = matches!(
            probe_state,
            LiveLoadState::Loaded(AntseedBuyerProbeOutcome::VerifierMismatch { .. })
        );
        let disk_needs_attention = verifier.as_ref().is_some_and(|v| {
            v.status == "drifted" || (v.status == "missing" && req_v) || v.status == "unsafe_path"
        });

        if disk_needs_attention || probe_is_mismatch {
            let v_status = verifier.as_ref().map(|v| v.status.as_str());
            let title = match v_status {
                Some("unsafe_path") => "Unsafe plugins folder",
                Some("drifted") => "Verifier version drift",
                Some("missing") => "Prepare pinned verifier before serving",
                _ => "Verifier version conflict",
            };
            let body = verifier
                .as_ref()
                .and_then(|v| v.detail.clone())
                .or_else(|| match probe_state {
                    LiveLoadState::Loaded(AntseedBuyerProbeOutcome::VerifierMismatch {
                        detail,
                        ..
                    }) => Some(detail.clone()),
                    _ => None,
                })
                .unwrap_or_else(|| "Pinned verifier needs attention before starting.".into());
            let mut warn = banner(NoticeTone::SecurityOrange, title, body, cx);
            let pin_candidate = verifier
                .as_ref()
                .and_then(|v| v.pinned_version.clone())
                .or(probe_mismatch_pin);
            if let Some(pin) = pin_candidate
                && v_status != Some("unsafe_path")
                && self.local.antseed_confirming_repair.is_none()
            {
                let label = if v_status == Some("drifted") {
                    format!("Repair Verifier ({pin})…")
                } else {
                    format!("Prepare Verifier ({pin})…")
                };
                let cb = cx.listener(move |t, _, _, cx| {
                    t.local.antseed_confirming_repair = Some(pin.clone());
                    cx.notify();
                });
                warn = warn.child(btn(
                    "antseed-repair-open",
                    label,
                    Btn::Primary,
                    disabled,
                    cb,
                ));
            }
            rows.push(warn.into_any_element());
        }

        if let Some(pin) = self.local.antseed_confirming_repair.clone() {
            let msg = format!(
                "Authorize with OS owner presence to run \
                 `npm install --ignore-scripts @antseed/antseed-verifier@{pin}` \
                 in ~/.antseed/plugins and auto-restart an owned buyer with --require-verifier."
            );
            let confirm = v_primary(
                "antseed-repair-confirm",
                "Confirm with OS Auth & Prepare",
                disabled,
                Self::execute_antseed_verifier_repair,
                cx,
            );
            let cancel_cb = cx.listener(|t, _, _, cx| {
                t.local.antseed_confirming_repair = None;
                cx.notify();
            });
            let cancel = act_btn("antseed-repair-cancel", "Cancel", Btn::Ghost, cancel_cb);
            let box_el = banner(
                NoticeTone::InfoBlue,
                "Confirm Verifier Preparation",
                msg,
                cx,
            )
            .child(btn_pair(confirm, cancel));
            rows.push(box_el.into_any_element());
        }
        if let Some((ok, msg)) = self.local.antseed_verifier_note.as_ref() {
            let tone = if *ok {
                NoticeTone::InfoBlue
            } else {
                NoticeTone::ErrorRed
            };
            rows.push(notice_banner(tone, msg.clone(), None, cx).into_any_element());
        }

        // Inline Try / Ask prompt box (preserves user's draft prompt on VerifierMismatch!)
        if let Some(inp) = self.local.antseed_cockpit.try_prompt_input.as_ref() {
            let ask_cb = cx.listener(|t, _, _, cx| t.run_antseed_try_ask(cx));
            rows.push(
                wrap_bar()
                    .gap_1p5()
                    .child(
                        Input::new(inp)
                            .id("antseed-try-ask-input")
                            .flex_1()
                            .min_w(px(180.)),
                    )
                    .child(btn(
                        "antseed-try-ask-send",
                        if try_busy {
                            "Asking…"
                        } else {
                            "Try / Ask Buyer"
                        },
                        Btn::Primary,
                        disabled || try_busy || needs_verification,
                        ask_cb,
                    ))
                    .into_any_element(),
            );
        }
        if let Some(outcome) = self.local.antseed_cockpit.try_ask_outcome.as_ref() {
            let el = match outcome {
                AntseedTryAskOutcome::Answer {
                    content,
                    model,
                    prompt_tokens,
                    completion_tokens,
                } => kv_sub(
                    format!("Buyer Answer · {model}"),
                    end_truncate(content, 260),
                    format!("{prompt_tokens} in · {completion_tokens} out"),
                    cx,
                ),
                AntseedTryAskOutcome::VerifierMismatch { detail, .. } => banner(
                    NoticeTone::SecurityOrange,
                    "Verifier conflict (draft preserved)",
                    detail.clone(),
                    cx,
                )
                .into_any_element(),
                AntseedTryAskOutcome::VerificationFailed { detail }
                | AntseedTryAskOutcome::DepositRequired { detail }
                | AntseedTryAskOutcome::Failed { detail } => banner(
                    NoticeTone::ErrorRed,
                    "Try / Ask failed (draft preserved)",
                    detail.clone(),
                    cx,
                )
                .into_any_element(),
            };
            rows.push(el);
        }

        // Plane-B Base Wallet, USDC Balance & Deposit Watcher
        let wallet_busy = self.local.antseed_cockpit.wallet_slot.is_active();
        let wallet_cb = cx.listener(|t, _, _, cx| t.load_antseed_wallet_async(cx));
        let wallet_sub = match self.local.antseed_cockpit.wallet.loaded() {
            Some(w) if w.error.is_none() => format!(
                "Wallet: {} · USDC: {} · Gas: {} · {}",
                end_truncate(w.wallet_address.as_deref().unwrap_or("none"), 20),
                end_truncate(w.usdc_balance.as_deref().unwrap_or("unknown"), 16),
                end_truncate(w.eth_gas_balance.as_deref().unwrap_or("unknown"), 16),
                end_truncate(
                    w.deposit_summary
                        .as_deref()
                        .unwrap_or("no deposit status"),
                    48
                )
            ),
            Some(w) => w.error.clone().unwrap_or_else(|| "Wallet check failed".into()),
            None => "Inspect Base buyer identity, USDC balance, ETH gas, and deposit status (desktop-only).".into(),
        };
        rows.push(action_row(
            "Base Buyer Wallet & Deposits",
            wallet_sub,
            (
                "antseed-wallet-check",
                if wallet_busy {
                    "Checking…"
                } else {
                    "Check Wallet"
                },
                Btn::Ghost,
                dis || wallet_busy,
            ),
            wallet_cb,
            cx,
        ));
        let auth_cb = cx.listener(|t, _, _, cx| {
            t.run_antseed_owner_action(
                AntseedActionRequest {
                    action: "authorize_self".into(),
                    ..Default::default()
                },
                cx,
            );
        });
        let wd_cb = cx.listener(|t, _, _, cx| {
            let amt = t
                .local
                .antseed_cockpit
                .ants_amount_input
                .as_ref()
                .map(|i| i.read(cx).value().to_string())
                .filter(|s| !s.trim().is_empty());
            t.run_antseed_owner_action(
                AntseedActionRequest {
                    action: "buyer_withdraw".into(),
                    amount_usdc: amt,
                    ..Default::default()
                },
                cx,
            );
        });
        rows.push(row_sub(
            "Buyer Deposit Controls",
            "Owner-authenticated Base USDC channel authorization & withdrawals.",
            btn_pair(
                btn(
                    "antseed-buyer-authorize",
                    "Allow Withdrawals",
                    Btn::Ghost,
                    disabled,
                    auth_cb,
                ),
                btn(
                    "antseed-buyer-withdraw",
                    "Withdraw USDC…",
                    Btn::Ghost,
                    disabled,
                    wd_cb,
                ),
            ),
            cx,
        ));

        if let Some(sel) = &nav.selected_offer {
            let mut sd = format!(
                "Offer {} · {} · {}",
                sel.offer_id, sel.provider_id, sel.model_id
            );
            if let Some(route) = &sel.route {
                sd.push_str(&format!(" · {route}"));
            }
            let t = format!("Selected Offer · {}", sel.label);
            rows.push(kv_sub(t, sd, sel.price_label.clone(), cx));
        } else {
            let cb = cx.listener(|t, _, w, cx| t.browse_free_antseed_offers(w, cx));
            let b = (
                "antseed-browse-free-cta",
                "Browse free offers",
                Btn::Primary,
                false,
            );
            let d = "Filter offers in Network or browse free peer offers.";
            rows.push(action_row("No Offer Selected Yet", d, b, cb, cx));
        }

        let unsafe_verifier = req_v && verifier.as_ref().is_some_and(|v| v.status == "unsafe_path");
        let buyer_step = if unsafe_verifier {
            Some(
                "Remove symlinks inside ~/.antseed/plugins before starting a verified session."
                    .into(),
            )
        } else if req_v
            && verifier
                .as_ref()
                .is_some_and(|v| matches!(v.status.as_str(), "drifted" | "missing"))
        {
            Some(
                "Prepare the pinned verifier above before starting with verification required."
                    .into(),
            )
        } else if req_v {
            Some("Passes --require-verifier so the buyer prepares its pinned verifier before serving.".into())
        } else {
            None
        };
        let buyer = (
            "antseed-propose-buyer",
            "Propose Buyer Start…",
            "buyer_start",
            "Start Antseed P2P Buyer",
        );
        rows.push(self.antseed_proposal_row(buyer, buyer_step, dis || unsafe_verifier, cx));
        let back = cx.listener(|t, _, w, cx| t.set_antseed_sub_tab(AntseedSubTab::Network, w, cx));
        let b = (
            "antseed-back-to-network",
            "← Back to Network",
            Btn::Ghost,
            false,
        );
        rows.push(action_row(
            "Network",
            "Keep these filters and sort order.",
            b,
            back,
            cx,
        ));
        grouped_rows("antseed-use-group", rows, cx)
            .test_support()
            .into_any_element()
    }

    fn render_antseed_serve_tab(
        &self,
        hro: &AntseedHealthReadout,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let rt = self.local.antseed_cockpit.runtime.loaded();
        let action_busy = self.local.antseed_cockpit.action_slot.is_active();
        let seller_owned = rt.is_some_and(|r| r.seller_owned);
        let seller_state = rt.map_or(hro.health.seller_state.as_str(), |r| {
            r.seller_state.as_str()
        });
        let info = kv_sub(
            "Direct P2P Seller vs. Colony",
            "Direct P2P Seller requires a public host:port; Colony serves inference with zero port forwarding.",
            seller_state.to_owned(),
            cx,
        );
        let seller_ctrl = if seller_owned {
            let stop_cb = cx.listener(|t, _, _, cx| {
                t.run_antseed_owner_action(
                    AntseedActionRequest {
                        action: "seller_stop".into(),
                        ..Default::default()
                    },
                    cx,
                );
            });
            btn(
                "antseed-seller-stop-live",
                "Stop Seller",
                Btn::Ghost,
                action_busy,
                stop_cb,
            )
        } else {
            let start_cb = cx.listener(|t, _, _, cx| {
                t.run_antseed_owner_action(
                    AntseedActionRequest {
                        action: "seller_start".into(),
                        ..Default::default()
                    },
                    cx,
                );
            });
            btn(
                "antseed-seller-start-live",
                "Start Seller",
                Btn::Primary,
                dis || action_busy,
                start_cb,
            )
        };
        let reg_cb = cx.listener(|t, _, _, cx| {
            t.run_antseed_owner_action(
                AntseedActionRequest {
                    action: "seller_register".into(),
                    ..Default::default()
                },
                cx,
            );
        });
        let live_row = row_sub(
            "Managed P2P Seller Process",
            "Launch or register an owned Antseed P2P Seller behind OS owner presence.",
            btn_pair(
                seller_ctrl,
                btn(
                    "antseed-seller-register-live",
                    "Register Seller",
                    Btn::Ghost,
                    dis || action_busy,
                    reg_cb,
                ),
            ),
            cx,
        );
        let pr = (
            "antseed-propose-seller",
            "Propose Seller Start…",
            "seller_start",
            "Start Antseed P2P Seller",
        );
        let start = self.antseed_proposal_row(pr, hro.seller_step.clone(), dis, cx);
        let rows = [info, live_row, self.antseed_local_models_row(cx), start];
        grouped_rows("antseed-serve-group", rows, cx).into_any_element()
    }

    fn render_antseed_ants_tab(
        &self,
        hro: &AntseedHealthReadout,
        ledger: &AntseedColonyLedgerFile,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let action_busy = self.local.antseed_cockpit.action_slot.is_active();
        let ants_live = self
            .local
            .antseed_cockpit
            .wallet
            .loaded()
            .and_then(|w| w.ants_summary.clone())
            .unwrap_or_else(|| {
                "Click Check Wallet in Use or Stake below after owner confirmation.".into()
            });
        let pr = (
            "antseed-propose-stake",
            "Propose ANTS Stake…",
            "stake",
            "Stake ANTS on Base",
        );
        let reconcile = (
            "antseed-propose-reconcile",
            "Propose Earnings Reconcile…",
            "private_funds_reconcile",
            "Reconcile Antseed Earnings in Private Funds",
        );
        let pending = format!("{} pending", hro.pending_proposals);
        let settled = format!(
            "{} USDC claimable",
            format_usd_micros(ledger.settlement.settled_claimable_micro_usd)
        );
        let r0 = kv_sub("ANTS Staking & Rewards", ants_live, pending, cx);
        let r1 = kv_sub(
            "Colony Settlement Ledger",
            format!(
                "Tracked on {} independently of UI receipts.",
                ledger.settlement.chain_label()
            ),
            settled,
            cx,
        );
        let mut rows = vec![r0, r1];
        if let Some(inp) = self.local.antseed_cockpit.ants_amount_input.as_ref() {
            let mk = |id: &'static str, lbl: &'static str, act: &'static str, primary: bool| {
                let cb = cx.listener(move |t, _, _, cx| {
                    let amt = t
                        .local
                        .antseed_cockpit
                        .ants_amount_input
                        .as_ref()
                        .map(|i| i.read(cx).value().to_string())
                        .filter(|s| !s.trim().is_empty());
                    t.run_antseed_owner_action(
                        AntseedActionRequest {
                            action: act.into(),
                            amount_usdc: amt,
                            ..Default::default()
                        },
                        cx,
                    );
                });
                btn(
                    id,
                    lbl,
                    if primary { Btn::Primary } else { Btn::Ghost },
                    dis || action_busy,
                    cb,
                )
            };
            rows.push(
                wrap_bar()
                    .gap_1p5()
                    .child(Input::new(inp).id("antseed-ants-amount-input").w(px(170.)))
                    .child(mk("antseed-ants-stake-live", "Stake", "stake", true))
                    .child(mk(
                        "antseed-ants-claim-live",
                        "Claim Rewards",
                        "claim_rewards",
                        false,
                    ))
                    .child(mk("antseed-ants-extend-live", "Extend", "extend", false))
                    .child(mk(
                        "antseed-ants-maxlock-live",
                        "Max Lock",
                        "max_lock",
                        false,
                    ))
                    .child(mk(
                        "antseed-ants-withdraw-live",
                        "Withdraw",
                        "withdraw",
                        false,
                    ))
                    .into_any_element(),
            );
        }
        rows.push(self.antseed_proposal_row(pr, None, dis, cx));
        rows.push(self.antseed_proposal_row(reconcile, None, dis, cx));
        grouped_rows("antseed-ants-group", rows, cx).into_any_element()
    }
}

fn render_colony_session_row(sess: &AntseedColonySessionRecord, cx: &App) -> AnyElement {
    let e2ee = pick(sess.e2ee_active, "P-256 E2EE", "Standard");
    let share = sess
        .worker_share_bps
        .map(|bps| format!(" · {:.1}% share", f64::from(bps) / 100.0))
        .unwrap_or_default();
    let title = format!(
        "{} · {}",
        if sess.service.is_empty() {
            "Colony session"
        } else {
            &sess.service
        },
        if sess.model_id.is_empty() {
            "Local model"
        } else {
            &sess.model_id
        }
    );
    let detail = format!(
        "{} · {} · {e2ee} · Metered {} · Free {} · Checks {}{share}",
        if sess.pool_label.is_empty() {
            "Colony Pool"
        } else {
            &sess.pool_label
        },
        if sess.engine.is_empty() {
            "local engine"
        } else {
            &sess.engine
        },
        format_thousands(sess.metered_requests),
        format_thousands(sess.free_requests),
        format_thousands(sess.health_checks),
    );
    kv_sub(title, detail, sess.phase.clone(), cx)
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
