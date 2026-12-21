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
use cloak_platform::chrome::{AppsSubRoute, CloakDestination, PrivateFundsSubRoute, WorkSubRoute};
use cloak_ui_kit::{
    BreakUiMode, Btn, FormPageBuilder, Format, MetricStrip, NoticeTone, PostureBanner, Row,
    SectionTabs, StatusPill, UiSurface,
};
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, tooltip::Tooltip, v_flex};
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
}

impl AntseedCockpitState {
    pub(crate) fn cancel_in_flight(&mut self) {
        self.ledger_slot.cancel();
        self.heatmap_slot.cancel();
    }

    pub(crate) fn on_posture_down(&mut self, locked: bool) {
        self.cancel_in_flight();
        self.buyer_probe = LiveLoadState::NotLoaded;
        if locked {
            self.ledger = LiveLoadState::NotLoaded;
            self.ledger_checked_at = None;
            self.heatmap = LiveLoadState::NotLoaded;
            self.heatmap_checked_at = None;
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
            ("Prepared", format!("v{pin} verified before serving"))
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
        let ev = Format::plural(day.total as usize, "event", "events");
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
    pub(crate) fn refresh_antseed_cockpit_async(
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
                        .child(StatusPill::dot(tone, 7.0, cx))
                        .child(
                            v_flex()
                                .min_w_0()
                                .child(div().text_xs().font_medium().truncate().child(name))
                                .child(UiSurface::quiet(state_text, cx)),
                        ),
                )
                .child(Btn::act(id, "Open", Btn::Ghost, cb))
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
                            .child(UiSurface::quiet(label, cx)),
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
                Format::plural(map.active_days, "day", "days"),
                Format::thousands(u64::from(map.total_events)),
                Format::thousands(u64::from(map.antseed_colony_events)),
                Format::thousands(u64::from(map.other_work_events)),
            )
        };

        let legend = h_flex()
            .gap_1()
            .items_center()
            .flex_shrink_0()
            .child(UiSurface::quiet("Less", cx))
            .children((0u8..=4).map(|lvl| {
                div()
                    .size(px(10.))
                    .rounded(px(2.))
                    .bg(heatmap_cell_bg(lvl, dark, cx))
                    .border_1()
                    .border_color(cx.theme().border)
            }))
            .child(UiSurface::quiet("More", cx));

        let foot_note = if map.total_events == 0 {
            "Activity populates from durable Colony serving and Work logs (zero fabricated counts)."
        } else {
            "28-day UTC utilization across Antseed Colony, Pearl, Arkhai, POIDH, IMD, and Bio."
        };

        UiSurface::card("work-overview-heatmap", cx)
            .role(Role::Region)
            .aria_label("Serving Fleet & 28-Day Activity")
            .child(
                UiSurface::bar()
                    .justify_between()
                    .child(UiSurface::section_header(
                        "Serving Fleet & 28-Day Activity",
                        Some((summary_text).into()),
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
            .child(UiSurface::quiet(foot_note, cx))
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
            Format::plural(active_sessions, "active session", "active sessions")
        } else {
            format!("{} local · {} ready", h.local_model_count, installed_local)
        };
        let lease_sub = h
            .colony_memory_lease_bytes
            .or_else(|| ledger.sessions.first().and_then(|s| s.memory_lease_bytes))
            .map(|b| format!("{} MemoryGovernor lease", Format::bytes(b)))
            .unwrap_or_else(|| "No active MemoryGovernor lease".into());

        let wallet_positions = self.desktop_wallet_position_count(s, cx);
        let (wallet_val, wallet_sub) = if s.locked {
            (
                "Locked".into(),
                "Unlock to inspect settlement ledger".into(),
            )
        } else if ledger.ledger_present {
            let settled = Format::usd_micros(ledger.settlement.settled_claimable_micro_usd);
            let today = Format::usd_micros(ledger.settlement.pool_est_today_micro_usd);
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
                    Format::plural(wallet_positions, "wallet position", "wallet positions")
                )
            } else {
                "Durable settlement ledger · Separate from UI receipts".into()
            };
            ("$0.00 USDC".into(), desktop_note)
        };

        let metrics = MetricStrip::tuples(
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
        let tabs = SectionTabs::choices("antseed-tab", Tab::ITEMS, active, on_tab);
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
        UiSurface::col()
            .child(UiSurface::section_header(
                "Antseed · Serving Inference with Colony",
                Some((hdr_s).into()),
                cx,
            ))
            .when_some(hro.error.clone(), |el, e| {
                el.child(
                    PostureBanner::new(NoticeTone::Neutral, "Antseed health readout")
                        .body(e)
                        .render(cx),
                )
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
                el.child(Btn::act("antseed-funds", "Private Funds…", Btn::Ghost, cb))
            })
            .child(FormPageBuilder::kv_group("antseed-health-group", hr, cx))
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
        let actions = UiSurface::row_wrap()
            .child(Btn::act(
                "antseed-handoff-models",
                models_label,
                Btn::Ghost,
                on_models,
            ))
            .child(Btn::act(
                "antseed-handoff-agent",
                agent_label,
                Btn::Ghost,
                on_agent,
            ))
            .child(Btn::act(
                "antseed-handoff-wallet",
                wallet_label,
                Btn::Ghost,
                on_wallet,
            ))
            .child(Btn::act(
                "antseed-handoff-chat",
                "Test in Chat",
                Btn::Ghost,
                on_chat,
            ));

        UiSurface::card("antseed-desktop-handoffs", cx)
            .role(Role::Region)
            .aria_label("Antseed Desktop Runtime Handoffs")
            .child(
                UiSurface::bar()
                    .justify_between()
                    .child(UiSurface::section_header(
                        "Desktop Runtime Handoffs",
                        Some(
                            "Reuse downloaded local weights, review agent proposals, or \
                             reconcile Base USDC."
                                .into(),
                        ),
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
        Row::action("Local Models", reuse, b, cb, cx)
    }

    fn render_antseed_colony_tab(
        &self,
        hro: &AntseedHealthReadout,
        ledger: &AntseedColonyLedgerFile,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let h = &hro.health;
        let is_macos = self.service.platform_capabilities().os == "macos";
        let status = if is_macos {
            hro.colony_status
                .as_deref()
                .unwrap_or("Unknown")
                .replace('_', " ")
        } else {
            "Gated pending sandbox confinement & drain-stop".into()
        };
        let power = pick(h.host_on_battery, "On battery", "Plugged in");
        let heat = pick(h.host_high_thermal, "Running hot", "Normal temperature");
        let plan = pick(h.colony_plan_ready, "Plan ready", "Plan incomplete");
        let memory = h
            .colony_memory_lease_bytes
            .map(Format::bytes)
            .unwrap_or_else(|| "Unknown".into());
        let suffix = hro
            .colony_step
            .as_deref()
            .filter(|_| is_macos)
            .map(|step| format!(" {step}"))
            .unwrap_or_default();
        let host = format!(
            "{power} · {heat} · Memory {memory} · {plan} · {} local · {} downloaded.{suffix}",
            h.local_model_count, h.downloaded_cloak_model_count
        );
        let mut rows = vec![Row::kv_sub("Colony Serving Readiness", host, status, cx)];
        let warn = |text| {
            PostureBanner::new(NoticeTone::SecurityOrange, "Colony")
                .body(text)
                .render(cx)
        };
        if h.external_colony_running {
            rows.push(
                warn("Quit the standalone Antseed Colony app before starting Cloak’s built-in worker.")
                    .into_any_element(),
            );
        }
        if h.colony_free_limit_needed {
            rows.push(warn("Set Free requests/hr above 0 for the Free pool.").into_any_element());
        }

        if ledger.sessions.is_empty() {
            rows.push(Row::kv_sub(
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
        let settled_str = Format::usd_micros(st.settled_claimable_micro_usd);
        let pending_str = Format::usd_micros(st.pending_channel_micro_usd);
        let est_today = Format::usd_micros(st.pool_est_today_micro_usd);
        let est_7d = Format::usd_micros(st.pool_est_7d_micro_usd);
        let est_all = Format::usd_micros(st.pool_est_total_micro_usd);
        let contract = pick(
            st.pool_contract_verified,
            "Verified pool contract",
            "Unverified pool",
        );
        let payout_note = st
            .short_payout_wallet()
            .map(|w| format!("Linked payout {w}"))
            .unwrap_or_else(|| "No payout wallet linked yet".into());
        let chain = st.chain_label();
        let settlement_detail = format!(
            concat!(
                "Claimable {settled_str} · Pending channel {pending_str} · ",
                "Pool estimates (informational): today {est_today}, 7d {est_7d}, ",
                "all-time {est_all}. {contract} on {chain} · {payout_note}. ",
                "Separate from UI receipts."
            ),
            settled_str = settled_str,
            pending_str = pending_str,
            est_today = est_today,
            est_7d = est_7d,
            est_all = est_all,
            contract = contract,
            chain = chain,
            payout_note = payout_note,
        );
        rows.push(Row::kv_sub(
            "Durable Earnings & Settlement",
            settlement_detail,
            format!("{settled_str} USDC"),
            cx,
        ));

        let payout_pr = (
            "antseed-propose-payout-link",
            "Propose Payout Link…",
            "colony_link_payout",
            "Link Antseed Colony Payout Wallet",
        );
        rows.push(self.antseed_proposal_row(
            payout_pr,
            Some("Binds your worker identity to a verified Base payout address with owner approval.".into()),
            dis,
            cx,
        ));

        rows.push(self.antseed_local_models_row(cx));
        if is_macos && h.local_model_count == 0 && h.downloaded_cloak_model_count > 0 {
            let model = (
                "antseed-start-downloaded",
                "Start Downloaded Cloak Model…",
                "start_downloaded_model",
                "Start Downloaded Cloak Model",
            );
            rows.push(self.antseed_proposal_row(model, Some("No extra download.".into()), dis, cx));
        }
        let (verb, act) = match h.colony_phase.as_str() {
            "sharing" => ("Pause", "colony_pause"),
            "paused" => ("Resume", "colony_resume"),
            _ => ("Start", "colony_start_paid"),
        };
        let unsafe_start = !is_macos || h.external_colony_running || h.host_high_thermal;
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
        UiSurface::group_rows("antseed-colony-group", rows, cx)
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
        let probe_state = &self.local.antseed_cockpit.buyer_probe;
        let result = match probe_state {
            LiveLoadState::Loaded(AntseedBuyerProbeOutcome::Ready {
                model_count,
                model_ids,
            }) => {
                let count = Format::plural(*model_count, "model discovered", "models discovered");
                if model_ids.is_empty() {
                    count
                } else {
                    format!(
                        "{count} · {}",
                        Format::end_truncate(&model_ids.join(", "), 48)
                    )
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
        let disabled = dis || self.refresh_busy;
        let check = ("antseed-check-buyer", "Check Buyer", Btn::Ghost, disabled);
        let mut rows = vec![Row::view_action(
            url,
            result,
            check,
            Self::probe_antseed_buyer,
            cx,
        )];

        if let LiveLoadState::Loaded(AntseedBuyerProbeOutcome::VerificationFailed { detail }) =
            probe_state
        {
            rows.push(
                PostureBanner::new(NoticeTone::SecurityOrange, "Seller verification failed")
                    .body(format!(
                        "{detail} The local buyer is reachable; pick another verified seller."
                    ))
                    .render(cx)
                    .into_any_element(),
            );
        }

        let req_v = self.local.antseed_require_verifier;
        let (_, v_summary) = verifier_cockpit_summary(verifier.as_ref(), req_v);
        let toggle_v = |view: &mut Self, cx: &mut Cx| {
            view.local.antseed_require_verifier = !view.local.antseed_require_verifier;
            cx.notify();
        };
        let v_btn = Btn::v_toggle(
            "antseed-require-verifier",
            pick(
                req_v,
                "Verification: Required",
                "Verification: Antseed settings",
            ),
            req_v,
            toggle_v,
            cx,
        );
        rows.push(Row::sub("Peer Verification", v_summary, v_btn, cx));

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
            let mut warn = PostureBanner::new(NoticeTone::SecurityOrange, title)
                .body(body)
                .render(cx);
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
                warn = warn.child(Btn::of(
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
                "Run `npm install --ignore-scripts @antseed/antseed-verifier@{pin}` in ~/.antseed/plugins and verify {pin} before serving."
            );
            let confirm = Btn::v_primary(
                "antseed-repair-confirm",
                "Confirm & Prepare",
                disabled,
                Self::execute_antseed_verifier_repair,
                cx,
            );
            let cancel_cb = cx.listener(|t, _, _, cx| {
                t.local.antseed_confirming_repair = None;
                cx.notify();
            });
            let cancel = Btn::act("antseed-repair-cancel", "Cancel", Btn::Ghost, cancel_cb);
            let box_el = PostureBanner::new(NoticeTone::InfoBlue, "Confirm Verifier Preparation")
                .body(msg)
                .render(cx)
                .child(Btn::pair(confirm, cancel));
            rows.push(box_el.into_any_element());
        }
        if let Some((ok, msg)) = self.local.antseed_verifier_note.as_ref() {
            let tone = if *ok {
                NoticeTone::InfoBlue
            } else {
                NoticeTone::ErrorRed
            };
            rows.push(
                PostureBanner::new(tone, msg.clone())
                    .maybe_body(None)
                    .render(cx)
                    .into_any_element(),
            );
        }
        if let Some(sel) = &nav.selected_offer {
            let mut sd = format!(
                "Offer {} · {} · {}",
                sel.offer_id, sel.provider_id, sel.model_id
            );
            if let Some(route) = &sel.route {
                sd.push_str(&format!(" · {route}"));
            }
            let t = format!("Selected Offer · {}", sel.label);
            rows.push(Row::kv_sub(t, sd, sel.price_label.clone(), cx));
        } else {
            let cb = cx.listener(|t, _, w, cx| t.browse_free_antseed_offers(w, cx));
            let b = (
                "antseed-browse-free-cta",
                "Browse free offers",
                Btn::Primary,
                false,
            );
            let d = "Filter offers in Network or browse free peer offers.";
            rows.push(Row::action("No Offer Selected Yet", d, b, cb, cx));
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
        rows.push(Row::action(
            "Network",
            "Keep these filters and sort order.",
            b,
            back,
            cx,
        ));
        UiSurface::group_rows("antseed-use-group", rows, cx)
            .test_support()
            .into_any_element()
    }

    fn render_antseed_serve_tab(
        &self,
        hro: &AntseedHealthReadout,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let info = Row::kv_sub(
            "Direct P2P Seller vs. Colony",
            "Direct P2P Seller requires a public host:port; Colony serves inference with zero port forwarding.",
            "Optional",
            cx,
        );
        let pr = (
            "antseed-propose-seller",
            "Propose Seller Start…",
            "seller_start",
            "Start Antseed P2P Seller",
        );
        let start = self.antseed_proposal_row(pr, hro.seller_step.clone(), dis, cx);
        let rows = [info, self.antseed_local_models_row(cx), start];
        UiSurface::group_rows("antseed-serve-group", rows, cx).into_any_element()
    }

    fn render_antseed_ants_tab(
        &self,
        hro: &AntseedHealthReadout,
        ledger: &AntseedColonyLedgerFile,
        dis: bool,
        cx: &mut Cx,
    ) -> AnyElement {
        let sub = "Durable wallet balances stay isolated from Plane-A agent reads; staking requires owner approval.";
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
            Format::usd_micros(ledger.settlement.settled_claimable_micro_usd)
        );
        let r0 = Row::kv_sub("ANTS Staking & Rewards", sub, pending, cx);
        let r1 = Row::kv_sub(
            "Colony Settlement Ledger",
            format!(
                "Tracked on {} independently of UI receipts.",
                ledger.settlement.chain_label()
            ),
            settled,
            cx,
        );
        let rows = [
            r0,
            r1,
            self.antseed_proposal_row(pr, None, dis, cx),
            self.antseed_proposal_row(reconcile, None, dis, cx),
        ];
        UiSurface::group_rows("antseed-ants-group", rows, cx).into_any_element()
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
        Format::thousands(sess.metered_requests),
        Format::thousands(sess.free_requests),
        Format::thousands(sess.health_checks),
    );
    Row::kv_sub(title, detail, sess.phase.clone(), cx)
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
