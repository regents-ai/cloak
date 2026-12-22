//! `Local -> Benchmarks`: loopback SSE runner, Ed25519 JCS receipts, export/delete, and opt-in submit.

use crate::spheres::local::{
    break_ui::{BenchmarkReceiptRow, benchmark_receipts_for_mode},
    catalog::detect_host_hardware,
    content_tools::read_input_raw,
    registry::{
        direct_downloads_allowed, render_inline_mode_switch_bar, render_virtual_or_empty, vrow_line,
    },
    state::{BenchStoreStamp, LocalUiState, local_ui_entity},
};
use crate::workspace::WorkspaceWindow;
use cloak_core::{
    diagnostics::redact_diagnostic_text, security_profile::SecurityProfile, storage::file_stamp,
};
use cloak_desktop_service::domains::benchmarks::{
    BenchProgress, BenchStore, BenchSuiteKind, BenchmarkRunEvent, BenchmarkRunRequest,
    BenchmarkSubmitPreview, StoredBenchReceipt, is_strict_loopback_bench_url, verify_envelope,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, ConfirmSheet, FormPageBuilder, Format, NoticeTone, PageHeader,
    PrivacyBadgeTone, ProgressRow, StatusPill, UiSurface,
};
use gpui_kit::component::{
    Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    sheet::Sheet,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::Path;

const SUITES: &[(&str, &str)] = &[
    ("speed-mem-v1", "speed-mem-v1"),
    ("tool-call-v1", "tool-call-v1"),
];

fn safe_permalink(raw: &str) -> Option<&str> {
    let u = raw.trim();
    let ok = u.len() <= 512
        && u.starts_with("https://")
        && !u.chars().any(|c| c.is_control() || c.is_whitespace());
    ok.then_some(u)
}

fn is_cloak_signed(signer: Option<&str>, tier: &str) -> bool {
    signer.is_some() && tier == "cloak_signed"
}

fn bench_stamp(data_dir: &Path) -> BenchStoreStamp {
    let s = BenchStore::new(data_dir);
    (
        file_stamp(&s.receipts_dir()),
        file_stamp(&s.submissions_index_path()),
    )
}

fn receipt_badge(r: &BenchmarkReceiptRow, cx: &App) -> Div {
    let (lbl, tone) = if r.verified_signature {
        ("Ed25519 Verified", PrivacyBadgeTone::LocalOnly)
    } else if r.evidence_tier == "self_reported" {
        ("Unsigned", PrivacyBadgeTone::Caution)
    } else {
        ("Signature invalid", PrivacyBadgeTone::Caution)
    };
    StatusPill::privacy(lbl, tone, cx)
}

fn stored_receipt_to_row(r: &StoredBenchReceipt) -> BenchmarkReceiptRow {
    let (verified_signature, evidence_tier, signer_key_short) = match verify_envelope(&r.envelope) {
        Ok(v) => (
            is_cloak_signed(v.signer_key_id.as_deref(), &v.evidence_tier),
            v.evidence_tier,
            v.signer_key_id.map(|k| format!("ed25519:{k:.12}")),
        ),
        Err(_) => (false, "invalid".into(), None),
    };
    let p = &r.verification.payload;
    let ttft = p
        .metrics
        .ttft_ms
        .map_or_else(String::new, |ms| format!(" · TTFT {ms} ms"));
    let suite = match (p.metrics.cases_ok, p.metrics.cases_total) {
        (Some(ok), Some(tot)) => format!("{} ({ok}/{tot})", p.suite.id),
        _ => p.suite.id.clone(),
    };
    let headline = format!(
        "{}{ttft} · {:.1} GB peak",
        p.metrics.headline_value, p.metrics.peak_ram_gb
    );
    BenchmarkReceiptRow {
        id: r.envelope.payload_sha256.clone(),
        model_name: p.model.display_name.clone(),
        suite,
        headline,
        sha256_short: format!("sha256:{:.16}", r.envelope.payload_sha256),
        submitted: r.submission.is_some(),
        verified_signature,
        evidence_tier,
        signer_key_short,
        permalink: r.submission.as_ref().map(|s| s.permalink.clone()),
        is_live: true,
    }
}

fn progress_card(p: &BenchProgress, cx: &App) -> Stateful<Div> {
    let frac = if p.total_units > 0 {
        (p.completed_units as f32 / p.total_units as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let detail = [
        Some(format!("{}/{} units", p.completed_units, p.total_units)),
        p.live_tok_per_sec
            .filter(|v| v.is_finite())
            .map(|t| format!("{t:.1} tok/s")),
        p.live_ttft_ms.map(|ms| format!("TTFT {ms} ms")),
        p.cases_passed.map(|ok| format!("{ok} passed")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let pct = format!("{}%", (frac * 100.0).round() as u32);
    let title = format!("Live Loopback Benchmark · {}", p.stage);
    let row = ProgressRow::new(title, frac, pct)
        .subtitle(detail)
        .render(cx);
    UiSurface::card("bench-live-progress-card", cx).child(row)
}

impl LocalUiState {
    fn reset_bench_run(&mut self) -> u64 {
        if let Some(mut run) = self.active_benchmark.take() {
            run.request_cancel();
        }
        self.benchmark_gen = self.benchmark_gen.saturating_add(1);
        self.benchmark_gen
    }

    fn reset_bench_submit(&mut self) -> u64 {
        if let Some(mut sub) = self.active_bench_submit.take() {
            sub.cancel_and_abort();
        }
        self.bench_submit_gen = self.bench_submit_gen.saturating_add(1);
        self.bench_submit_gen
    }

    fn set_bench_receipts(&mut self, rows: Vec<StoredBenchReceipt>, stamp: BenchStoreStamp) {
        self.bench_receipts = rows;
        self.bench_store_stamp = Some(stamp);
        self.bench_receipts_loaded = true;
    }
}

impl WorkspaceWindow {
    fn bench_locked(&self, cx: &App) -> bool {
        self.session.read(cx).locked || !self.service.snapshot().is_ok_and(|s| !s.locked)
    }

    fn bench_guard(&mut self, action: &str, block_preview: bool, cx: &mut Context<Self>) -> bool {
        if self.bench_locked(cx) || (block_preview && self.is_any_break_ui_active(cx)) {
            self.set_local_status_notice(format!("Unlock Cloak before {action}."), cx);
            return false;
        }
        true
    }

    fn bench_err(&mut self, op: &str, err: impl std::fmt::Display, cx: &mut Context<Self>) {
        let msg = format!("{op}: {}", redact_diagnostic_text(&err.to_string()));
        self.set_local_status_notice(msg, cx);
    }

    fn load_bench_store(&self) -> (Vec<StoredBenchReceipt>, BenchStoreStamp) {
        (
            self.service.benchmark_list_receipts().unwrap_or_default(),
            bench_stamp(&self.service.data_dir()),
        )
    }

    fn sync_bench_receipts(&self, force: bool, cx: &mut Context<Self>) {
        let stamp = bench_stamp(&self.service.data_dir());
        let ent = local_ui_entity(&self.window_id, cx);
        let ui = ent.read(cx);
        if force || !ui.bench_receipts_loaded || ui.bench_store_stamp != Some(stamp) {
            let loaded = self.service.benchmark_list_receipts().unwrap_or_default();
            ent.update(cx, |s, _| s.set_bench_receipts(loaded, stamp));
            if force {
                cx.notify();
            }
        }
    }

    fn update_bench_gen(
        &mut self,
        expected_gen: u64,
        f: impl FnOnce(&mut LocalUiState),
        cx: &mut Context<Self>,
    ) -> bool {
        let ok = local_ui_entity(&self.window_id, cx).update(cx, |s, cx| {
            if s.benchmark_gen != expected_gen {
                return false;
            }
            f(s);
            cx.notify();
            true
        });
        cx.notify();
        ok
    }

    fn validate_submittable(&self, rid: &str) -> Result<StoredBenchReceipt, String> {
        let receipt = self
            .service
            .benchmark_list_receipts()
            .ok()
            .and_then(|v| v.into_iter().find(|r| r.envelope.payload_sha256 == rid))
            .ok_or_else(|| "Benchmark receipt is no longer present on disk.".to_owned())?;
        if receipt.submission.is_some() {
            return Err("This benchmark receipt was already submitted.".into());
        }
        match verify_envelope(&receipt.envelope) {
            Ok(v) if is_cloak_signed(v.signer_key_id.as_deref(), &v.evidence_tier) => Ok(receipt),
            Ok(_) => Err("Submission blocked: missing verified Cloak Ed25519 signature.".into()),
            Err(e) => Err(format!(
                "Submission blocked: signature check failed ({}).",
                redact_diagnostic_text(&e.to_string())
            )),
        }
    }

    fn start_local_benchmark_run(
        &mut self,
        suite_str: &'static str,
        ep_raw: String,
        model_id: String,
        cx: &mut Context<Self>,
    ) {
        let port = self.host_readonly.read(cx).host.door_port;
        let endpoint = match ep_raw.trim() {
            "" => format!("http://127.0.0.1:{port}"),
            custom => custom.to_owned(),
        };
        if !is_strict_loopback_bench_url(&endpoint) {
            let msg = format!(
                "Refused non-loopback endpoint '{endpoint}'. Use 127.0.0.1, localhost, or [::1]."
            );
            return self.set_local_status_notice(msg, cx);
        }
        let suite = BenchSuiteKind::parse(suite_str).unwrap_or(BenchSuiteKind::SpeedMem);
        let next_gen = local_ui_entity(&self.window_id, cx).update(cx, |s, _| s.reset_bench_run());
        let req = BenchmarkRunRequest {
            suite,
            endpoint: endpoint.clone(),
            model_id,
            display_name: None,
            runtime_engine: "Local server".into(),
            api_key: None,
        };
        let (handle, rx) = match self.service.benchmark_start_run(next_gen, req) {
            Ok(pair) => pair,
            Err(e) => return self.set_local_status_notice(e.to_string(), cx),
        };
        self.update_local_ui(cx, |s| {
            s.active_benchmark = Some(handle);
            s.bench_running = true;
            s.bench_progress = None;
            s.status_notice = Some(format!(
                "Running '{}' against {endpoint} (loopback only, 0 bytes out)…",
                suite.id()
            ));
        });
        cx.spawn(async move |weak, cx| {
            let mut reload = false;
            let notice = loop {
                match rx.recv().await {
                    Ok(BenchmarkRunEvent::Progress(p)) => {
                        let keep = weak.update(cx, |t, cx| {
                            t.update_bench_gen(next_gen, |s| s.bench_progress = Some(p), cx)
                        });
                        if !keep.unwrap_or(false) {
                            return;
                        }
                    }
                    Ok(BenchmarkRunEvent::Completed(st)) => {
                        reload = true;
                        let p = &st.verification.payload;
                        break format!(
                            "Saved Ed25519-signed receipt for {}: {} (sha256:{:.12}).",
                            p.model.display_name,
                            p.metrics.headline_value,
                            st.envelope.payload_sha256
                        );
                    }
                    Ok(BenchmarkRunEvent::Cancelled) => break "Benchmark cancelled.".into(),
                    Ok(BenchmarkRunEvent::Failed(m)) => break format!("Benchmark stopped: {m}"),
                    Err(_) => break "Benchmark stopped unexpectedly.".into(),
                }
            };
            let _ = weak.update(cx, |t, cx| {
                let fresh = reload.then(|| t.load_bench_store());
                t.update_bench_gen(
                    next_gen,
                    |s| {
                        if let Some(mut run) = s.active_benchmark.take() {
                            run.mark_finished();
                        }
                        s.bench_running = false;
                        s.bench_progress = None;
                        if let Some((rows, stamp)) = fresh {
                            s.set_bench_receipts(rows, stamp);
                        }
                        s.status_notice = Some(notice);
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    fn reject_submit(&self, msg: String, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| {
            s.bench_pending_submit_preview = None;
            s.status_notice = Some(msg);
        });
    }

    fn preflight_submit(
        &mut self,
        sha: &str,
        cx: &mut Context<Self>,
    ) -> Result<(u64, u64), String> {
        let snap = self
            .service
            .snapshot()
            .map_err(|_| "Could not read live session.")?;
        if snap.locked {
            return Err("Unlock Cloak before submitting a receipt.".into());
        }
        if !direct_downloads_allowed(snap.security_profile, snap.offline_session_enforced)
            || !self.require_local_downloads_allowed(cx)
        {
            return Err(
                "Opt-in submission requires Private cloud with Offline Session off.".into(),
            );
        }
        self.validate_submittable(sha)?;
        Ok((snap.policy_epoch, snap.service_generation))
    }

    fn confirm_submit_benchmark_receipt(&mut self, sha: String, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        let (start_epoch, start_sgen) = match self.preflight_submit(&sha, cx) {
            Ok(pair) => pair,
            Err(msg) => return self.reject_submit(msg, cx),
        };
        let next_gen =
            local_ui_entity(&self.window_id, cx).update(cx, |s, _| s.reset_bench_submit());
        let (handle, rx) = match self.service.benchmark_submit_receipt(next_gen, &sha, None) {
            Ok(pair) => pair,
            Err(e) => return self.reject_submit(redact_diagnostic_text(&e.to_string()), cx),
        };
        self.update_local_ui(cx, |s| {
            s.active_bench_submit = Some(handle);
            s.bench_pending_submit_preview = None;
            s.status_notice = Some("Submitting Ed25519 JCS receipt to regents.sh…".into());
        });
        cx.spawn(async move |weak, cx| {
            let res = rx.recv().await;
            let _ = weak.update(cx, |t, cx| {
                let ent = local_ui_entity(&t.window_id, cx);
                if ent.read(cx).bench_submit_gen != next_gen {
                    return;
                }
                let ok = t.service.snapshot().is_ok_and(|p| {
                    !p.locked
                        && p.policy_epoch == start_epoch
                        && p.service_generation == start_sgen
                        && direct_downloads_allowed(p.security_profile, p.offline_session_enforced)
                });
                let fresh = ok.then(|| t.load_bench_store());
                ent.update(cx, |s, cx| {
                    if let Some(mut h) = s.active_bench_submit.take() {
                        h.mark_finished();
                    }
                    let Some((rows, stamp)) = fresh else {
                        let msg = "Submission discarded after privacy or lock change.";
                        s.status_notice = Some(msg.into());
                        return cx.notify();
                    };
                    s.set_bench_receipts(rows, stamp);
                    s.status_notice = Some(match res {
                        Ok(Ok(sub)) => {
                            let u = safe_permalink(&sub.permalink).unwrap_or("permalink omitted");
                            format!("Submitted Ed25519-signed receipt ({}) — {u}", sub.id)
                        }
                        Ok(Err(m)) => format!("Submission stopped: {}", redact_diagnostic_text(&m)),
                        Err(_) => "Submission cancelled.".into(),
                    });
                    cx.notify();
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn export_benchmark_receipt(&mut self, rid: &str, cx: &mut Context<Self>) {
        if !self.bench_guard("exporting benchmark receipts", true, cx) {
            return;
        }
        let hex: String = rid
            .chars()
            .filter(char::is_ascii_hexdigit)
            .take(12)
            .collect();
        let stem = Format::pick(hex.is_empty(), "receipt", &hex);
        let dest = self
            .service
            .data_dir()
            .join("benchmarks/exports")
            .join(format!("bench-{stem}.json"));
        let res = self
            .service
            .benchmark_export_receipt_to_file(rid, &dest)
            .and_then(|p| Ok((p, self.service.benchmark_export_receipt_json(rid)?)));
        match res {
            Ok((path, json)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(json));
                let msg = format!("Exported verified JSON to {} and copied.", path.display());
                self.set_local_status_notice(msg, cx);
            }
            Err(e) => self.bench_err("Export failed", e, cx),
        }
    }

    fn delete_benchmark_receipt(&mut self, rid: &str, cx: &mut Context<Self>) {
        if !self.bench_guard("deleting benchmark receipts", true, cx) {
            return;
        }
        local_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            if s.active_bench_submit
                .as_ref()
                .is_some_and(|h| h.payload_sha256 == rid)
            {
                s.reset_bench_submit();
            }
        });
        match self.service.benchmark_delete_receipt(rid) {
            Ok(()) => {
                let (rows, stamp) = self.load_bench_store();
                self.update_local_ui(cx, |s| {
                    s.set_bench_receipts(rows, stamp);
                    if s.bench_pending_submit_preview
                        .as_ref()
                        .is_some_and(|p| p.payload_sha256 == rid)
                    {
                        s.bench_pending_submit_preview = None;
                    }
                    s.status_notice = Some("Deleted benchmark receipt from disk.".into());
                });
            }
            Err(e) => self.bench_err("Delete failed", e, cx),
        }
    }

    fn preview_benchmark_submit(&mut self, rid: &str, cx: &mut Context<Self>) {
        if !self.bench_guard("preparing an opt-in benchmark submission", false, cx)
            || !self.require_local_downloads_allowed(cx)
        {
            return;
        }
        if let Err(msg) = self.validate_submittable(rid) {
            return self.set_local_status_notice(msg, cx);
        }
        match self.service.benchmark_preview_submission(rid, None) {
            Ok(p) if is_cloak_signed(p.signer_key_id.as_deref(), &p.evidence_tier) => {
                self.update_local_ui(cx, |s| s.bench_pending_submit_preview = Some(p));
            }
            Ok(_) => self.set_local_status_notice("Cannot submit an unsigned receipt.".into(), cx),
            Err(e) => self.bench_err("Preview failed", e, cx),
        }
    }

    fn cancel_bench_run(&mut self, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| {
            s.reset_bench_run();
            s.bench_running = false;
            s.bench_progress = None;
            s.status_notice = Some("Cancelled active loopback benchmark.".into());
        });
    }

    fn cancel_bench_submit(&mut self, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |s| {
            s.reset_bench_submit();
            s.bench_pending_submit_preview = None;
            s.status_notice = Some("Cancelled opt-in benchmark submission.".into());
        });
    }

    fn render_submit_confirm_card(
        &self,
        p: BenchmarkSubmitPreview,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sha = p.payload_sha256;
        let signer = p
            .signer_key_id
            .as_deref()
            .map_or_else(|| "unsigned".into(), |k| format!("ed25519:{k:.16}"));
        let json: String = p.canonical_json_pretty.chars().take(1200).collect();
        let sub = format!(
            "Destination: {} · {} · {} · signer {signer}",
            p.destination_url,
            Format::bytes(p.bytes_to_send as u64),
            p.evidence_tier
        );
        let send = Btn::v_primary(
            "bench-submit-confirm-send",
            Format::pick(busy, "Submitting…", "Confirm & Submit Signed Receipt"),
            busy,
            move |t, cx| t.confirm_submit_benchmark_receipt(sha.clone(), cx),
            cx,
        );
        let cancel = Btn::v_ghost(
            "bench-submit-confirm-cancel",
            "Cancel",
            |t, cx| t.update_local_ui(cx, |s| s.bench_pending_submit_preview = None),
            cx,
        );
        let title = format!(
            "Confirm Opt-In Submission · {} ({})",
            p.model_name, p.suite_id
        );
        let preview = UiSurface::inset_text(json, true, cx)
            .id("bench-submit-json-preview")
            .max_h(px(140.))
            .overflow_y_scroll();
        UiSurface::titled_card(
            "bench-submit-confirm-card",
            title,
            Some(sub.into()),
            None,
            cx,
        )
        .child(Btn::pair(send, cancel))
        .child(preview)
    }

    fn open_bench_receipt_details(
        &self,
        r: BenchmarkReceiptRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (ws, ui) = (cx.entity(), local_ui_entity(&self.window_id, cx));
        window.open_sheet(cx, move |sheet, w, cx| {
            build_receipt_sheet(&ws, &ui, &r, sheet, w, cx)
        });
    }

    pub(crate) fn render_local_benchmarks_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_local_session_policy_observer(cx);
        self.sync_bench_receipts(false, cx);
        let sess = self.session.read(cx).clone();
        let door_port = self.host_readonly.read(cx).host.door_port;
        let break_mode = self.break_ui_mode(cx);
        let ui = local_ui_entity(&self.window_id, cx).read(cx);
        let (suite, running, submitting) = (
            ui.bench_suite,
            ui.bench_running,
            ui.active_bench_submit.is_some(),
        );
        let (scroll, progress, preview) = (
            ui.bench_scroll.clone(),
            ui.bench_progress.clone(),
            ui.bench_pending_submit_preview.clone(),
        );
        let (ep_in, mdl_in) = (
            ui.bench_endpoint_input.clone(),
            ui.bench_model_input.clone(),
        );
        let live_rows: Vec<_> = ui
            .bench_receipts
            .iter()
            .map(stored_receipt_to_row)
            .collect();
        let hw = detect_host_hardware();
        let submit_ok = !sess.locked
            && direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let receipts = benchmark_receipts_for_mode(&live_rows, break_mode);
        let read_only = sess.locked || break_mode != BreakUiMode::Normal;
        let inputs = v_flex()
            .w(px(300.))
            .max_w_full()
            .gap_1()
            .when_some(ep_in.as_ref(), |c, i| {
                c.child(Input::new(i).id("bench-endpoint-input").w_full())
            })
            .when_some(mdl_in.as_ref(), |c, i| {
                c.child(Input::new(i).id("bench-model-input").w_full())
            });
        let run_btn = Btn::v_primary(
            "bench-run-local-btn",
            Format::pick(running, "Running…", "Run Benchmark"),
            running,
            move |t, cx| {
                let (ep, mdl) = (read_input_raw(&ep_in, cx), read_input_raw(&mdl_in, cx));
                t.start_local_benchmark_run(suite, ep, mdl, cx);
            },
            cx,
        );
        let run_bar = UiSurface::row_wrap().child(run_btn).when(running, |b| {
            let cancel = Self::cancel_bench_run;
            b.child(Btn::view(
                "bench-cancel-local-btn",
                "Cancel",
                Btn::Danger,
                false,
                cancel,
                cx,
            ))
        });
        let hw_sub = format!(
            "{} · {} GB RAM · 0 bytes out · Ed25519 JCS receipts",
            hw.gpu_backend, hw.ram_gib
        );
        let refresh = Btn::v_ghost(
            "bench-refresh-receipts",
            "Refresh",
            |t, cx| {
                t.sync_bench_receipts(true, cx);
            },
            cx,
        );
        let header = PageHeader::new("Local Benchmarks")
            .subtitle(hw_sub)
            .posture("Loopback only · 0 bytes out", PrivacyBadgeTone::LocalOnly)
            .right(refresh)
            .render(cx);
        let heading = format!(
            "Signed Ed25519 JCS Receipts ({})",
            Format::plural(receipts.len(), "receipt", "receipts")
        );
        let empty = (
            "bench-receipts-empty",
            "No benchmark receipts recorded yet",
            "Run speed-mem-v1 or tool-call-v1 against a local loopback server.",
            None,
        );
        let list = render_virtual_or_empty(
            receipts,
            empty,
            "bench-receipts-virtual",
            (if narrow_320 { 156.0 } else { 92.0 }, 360.0),
            &scroll,
            cx,
            move |_, r, _, w, cx| render_bench_receipt_row(r, narrow_320, read_only, w, cx),
        );
        let suite_row = self.local_choice_row(
            "Deterministic Suite",
            "speed-mem-v1 (512/256/temp-0) or tool-call-v1 (12 strict JSON cases).",
            ("bench-suite", SUITES, suite),
            |s, v| s.bench_suite = v,
            cx,
        );
        let mut page = FormPageBuilder::new("local-benchmarks-page").standalone(header, cx);
        if let Some(prev) = preview.filter(|_| submit_ok) {
            page = page.standalone(self.render_submit_confirm_card(prev, submitting, cx), cx);
        }
        if submitting {
            let abort = Btn::view(
                "bench-submit-abort-btn",
                "Cancel Submission",
                Btn::Danger,
                false,
                Self::cancel_bench_submit,
                cx,
            );
            let sub = "Sending canonical JCS metrics to regents.sh (opt-in; zero prompts).";
            let card = UiSurface::titled_card(
                "bench-submit-inflight-card",
                "Submitting Ed25519-Signed Benchmark Receipt…",
                Some(sub.into()),
                Some(abort.into_any_element()),
                cx,
            );
            page = page.standalone(card, cx);
        }
        let ep_sub = format!(
            "Defaults to http://127.0.0.1:{door_port} (/v1/models). Non-loopback rejected."
        );
        page = page
            .bare_section("benchmarks-controls-group", cx)
            .row(suite_row)
            .sub("Loopback Target & Optional Model ID", ep_sub, inputs, cx)
            .sub(
                "Run Local Loopback Benchmark",
                "Connects to 127.0.0.1, localhost, or [::1]. Signs with Ed25519.",
                run_bar,
                cx,
            );
        if let Some(prog) = progress.as_ref() {
            page = page.standalone(progress_card(prog, cx), cx);
        }
        if sess.locked {
            let t = "Cloak is locked — receipt export, delete, and opt-in submission paused";
            let b = "Unlock Cloak to export, delete, or submit Ed25519-signed receipts.";
            page = page.banner(NoticeTone::SecurityOrange, t, Some(b.into()), cx);
        } else if !submit_ok {
            let lbl = Format::pick(
                sess.security_profile == SecurityProfile::AnonCloud,
                "Opt-in submission (requires Private cloud; paused under Anonymous cloud)",
                "Opt-in benchmark receipt submission",
            );
            let bar = render_inline_mode_switch_bar(
                "bench-submit-mode-switch",
                lbl,
                sess.security_profile,
                sess.offline_session_enforced,
                cx,
            );
            page = page.standalone(bar, cx);
        }
        let sec_hdr = UiSurface::section_header(
            heading,
            Some("Canonical JCS verified with SHA-256 + Ed25519.".into()),
            cx,
        );
        page = page.standalone(sec_hdr, cx).standalone(list, cx);
        if live_rows.is_empty() && break_mode == BreakUiMode::Normal {
            let note = "Stored in <data_dir>/benchmarks/receipts/ (owner-only 0600).";
            page = page.standalone(UiSurface::quiet(note, cx), cx);
        }
        page.finish_scroll(cx)
    }
}

fn build_receipt_sheet(
    ws_ent: &Entity<WorkspaceWindow>,
    ui_ent: &Entity<LocalUiState>,
    r: &BenchmarkReceiptRow,
    sheet: Sheet,
    w: &mut Window,
    cx: &mut App,
) -> Sheet {
    let (ws, ui) = (ws_ent.read(cx), ui_ent.read(cx));
    let sess = ws.session.read(cx);
    let live = ui
        .bench_receipts
        .iter()
        .find(|i| i.envelope.payload_sha256 == r.id);
    let submitted = r.submitted || live.is_some_and(|i| i.submission.is_some());
    let ro = !r.is_live
        || live.is_none()
        || ws.is_any_break_ui_active(cx)
        || sess.locked
        || ui.active_bench_submit.is_some();
    let allowed = direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
    let (sid, did, name) = (r.id.clone(), r.id.clone(), r.model_name.clone());
    let submit = Btn::of(
        format!("bench-submit-{}", r.id),
        Format::pick(submitted, "Submitted", "Submit (Opt-in)"),
        Btn::Primary,
        ro || submitted || !allowed || !r.verified_signature,
        w.listener_for(ws_ent, move |t, _, w, cx| {
            w.close_sheet(cx);
            t.preview_benchmark_submit(&sid, cx);
        }),
    );
    let delete = Btn::of(
        format!("bench-delete-{}", r.id),
        "Delete",
        Btn::Danger,
        ro,
        w.listener_for(ws_ent, move |_, _, w, cx| {
            confirm_receipt_delete(&did, &name, w, cx)
        }),
    );
    let note = if submitted {
        "This receipt was submitted."
    } else if !r.verified_signature {
        "Only verified receipts can be submitted."
    } else if !allowed {
        "Submission requires Private cloud with Offline Session off."
    } else {
        "Review the signed receipt before sending it to Regents."
    };
    let details = UiSurface::col()
        .child(UiSurface::selectable_text(
            "bench-detail-model",
            &r.model_name,
            cx,
        ))
        .child(UiSurface::quiet(r.suite.clone(), cx))
        .child(UiSurface::selectable_mono(
            "bench-detail-metrics",
            &r.headline,
            cx,
        ))
        .child(receipt_badge(r, cx))
        .child(UiSurface::selectable_mono(
            "bench-detail-sha",
            &r.sha256_short,
            cx,
        ))
        .when_some(r.signer_key_short.as_deref(), |c, s| {
            c.child(UiSurface::selectable_mono("bench-detail-signer", s, cx))
        })
        .when_some(r.permalink.as_deref().and_then(safe_permalink), |c, u| {
            c.child(UiSurface::selectable_text("bench-detail-link", u, cx))
        })
        .child(UiSurface::divider(cx))
        .child(UiSurface::quiet(note, cx))
        .child(submit);
    sheet
        .title("Benchmark receipt")
        .size(w.viewport_size().width.min(px(384.)))
        .child(details)
        .footer(delete)
}

fn render_bench_receipt_row(
    r: &BenchmarkReceiptRow,
    narrow_320: bool,
    read_only: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let rid = &r.id;
    let focus = window
        .use_keyed_state(format!("bench-more-focus-{rid}"), cx, |_, cx| {
            cx.focus_handle()
        })
        .read(cx)
        .clone();
    let (ws, export_id) = (cx.entity(), rid.clone());
    let link = r
        .permalink
        .as_deref()
        .and_then(safe_permalink)
        .map(str::to_owned);
    let export_dis = read_only || !r.is_live;
    let more = Button::new(format!("bench-more-{rid}"))
        .xsmall()
        .ghost()
        .label("More")
        .track_focus(&focus)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, w, _| {
            let id = export_id.clone();
            let export_click =
                w.listener_for(&ws, move |t, _, _, cx| t.export_benchmark_receipt(&id, cx));
            menu.action_context(focus.clone())
                .when_some(link.clone(), |m, url| {
                    let click = w.listener_for(&ws, move |t, _, _, cx| {
                        if !t.bench_locked(cx) {
                            cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                            t.set_local_status_notice("Copied benchmark link.".into(), cx);
                        }
                    });
                    m.item(PopupMenuItem::new("Copy Link").on_click(click))
                })
                .item(
                    PopupMenuItem::new("Export JSON")
                        .disabled(export_dis)
                        .on_click(export_click),
                )
        });
    let receipt = r.clone();
    let open = cx.listener(move |t, _, w, cx| t.open_bench_receipt_details(receipt.clone(), w, cx));
    let details = Btn::act(
        format!("bench-details-{rid}"),
        "Details",
        Btn::Primary,
        open,
    );
    let title = format!(
        "{} · {}",
        Format::end_truncate(&r.model_name, if narrow_320 { 24 } else { 52 }),
        r.suite
    );
    let sub = Format::end_truncate(&r.headline, if narrow_320 { 32 } else { 72 });
    let acts = UiSurface::row_wrap()
        .child(receipt_badge(r, cx))
        .child(details)
        .child(more);
    vrow_line(format!("bench-row-{rid}"), title, sub, acts, cx)
}

fn confirm_receipt_delete(
    rid: &str,
    model_name: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) {
    let (ws, id) = (cx.entity(), rid.to_owned());
    let title = format!(
        "Delete the receipt for {}?",
        Format::end_truncate(model_name, 48)
    );
    window.open_dialog(cx, move |dialog, w, _| {
        let id = id.clone();
        let cancel = Btn::primary("bench-delete-cancel", "Cancel", false, |_, w, cx| {
            w.close_dialog(cx)
        });
        let click = w.listener_for(&ws, move |t, _, w, cx| {
            w.close_dialog(cx);
            w.close_sheet(cx);
            t.delete_benchmark_receipt(&id, cx);
        });
        let confirm = Btn::act("bench-delete-confirm", "Delete receipt", Btn::Danger, click);
        ConfirmSheet::dialog(dialog, title.clone(), 420.0)
            .close_button(false)
            .child("This permanently deletes the local receipt. It won’t remove submitted results.")
            .footer(Btn::pair(cancel, confirm))
    });
}
