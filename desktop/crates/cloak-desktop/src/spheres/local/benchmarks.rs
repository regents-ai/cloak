//! Pillar 1, Page 2 (`Local -> Benchmarks`) renderer backed by real `cloak_core::benchmarks`
//! (`BenchStore`, loopback SSE runner, Ed25519 JCS verification, JSON export, delete, and
//! strictly opt-in `PrivateCloud && !offline` submission with explicit payload confirmation).

use crate::spheres::local::break_ui::{BenchmarkReceiptRow, benchmark_receipts_for_mode};
use crate::spheres::local::catalog::detect_host_hardware;
use crate::spheres::local::content_tools::read_input_raw;
use crate::spheres::local::registry::{
    direct_downloads_allowed, render_inline_mode_switch_bar, render_virtual_or_empty, vrow_line,
};
use crate::spheres::local::state::{BenchStoreStamp, LocalUiState, local_ui_entity};
use crate::workspace::WorkspaceWindow;
use cloak_core::diagnostics::redact_diagnostic_text;
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::file_stamp;
use cloak_desktop_service::domains::benchmarks::{
    BenchError, BenchStore, BenchSuiteKind, BenchmarkRunEvent, BenchmarkRunRequest,
    BenchmarkSubmitPreview, StoredBenchReceipt, is_strict_loopback_bench_url, verify_envelope,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, ConfirmSheet, Format, NoticeTone, PageHeader, PostureBanner,
    PrivacyBadgeTone, ProgressRow, Row, StatusPill, UiSurface,
};
use gpui_kit::component::{
    Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    input::Input,
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

fn safe_permalink(raw: &str) -> Option<&str> {
    let url = raw.trim();
    (url.len() <= 512
        && url.starts_with("https://")
        && !url.chars().any(|ch| ch.is_control() || ch.is_whitespace()))
    .then_some(url)
}

fn is_cloak_signed(signer: Option<&str>, tier: &str) -> bool {
    signer.is_some() && tier == "cloak_signed"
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
    let mut parts = vec![p.metrics.headline_value.clone()];
    if let Some(ttft) = p.metrics.ttft_ms {
        parts.push(format!("TTFT {ttft} ms"));
    }
    parts.push(format!("{:.1} GB peak", p.metrics.peak_ram_gb));
    let suite_label = match (p.metrics.cases_ok, p.metrics.cases_total) {
        (Some(ok), Some(total)) => format!("{} ({ok}/{total})", p.suite.id),
        _ => p.suite.id.clone(),
    };
    BenchmarkReceiptRow {
        id: r.envelope.payload_sha256.clone(),
        model_name: p.model.display_name.clone(),
        suite: suite_label,
        headline: parts.join(" · "),
        sha256_short: format!("sha256:{:.16}", r.envelope.payload_sha256),
        submitted: r.submission.is_some(),
        verified_signature,
        evidence_tier,
        signer_key_short,
        permalink: r.submission.as_ref().map(|s| s.permalink.clone()),
        is_live: true,
    }
}

impl LocalUiState {
    fn next_benchmark_run(&mut self) -> u64 {
        if let Some(mut run) = self.active_benchmark.take() {
            run.request_cancel();
        }
        self.benchmark_gen = self.benchmark_gen.saturating_add(1);
        self.benchmark_gen
    }

    fn next_benchmark_submit(&mut self) -> u64 {
        if let Some(mut submit) = self.active_bench_submit.take() {
            submit.cancel_and_abort();
        }
        self.bench_submit_gen = self.bench_submit_gen.saturating_add(1);
        self.bench_submit_gen
    }

    fn finish_benchmark_run(
        &mut self,
        generation: u64,
        notice: String,
        receipts: Option<(Vec<StoredBenchReceipt>, BenchStoreStamp)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.benchmark_gen != generation {
            return false;
        }
        if let Some(mut run) = self.active_benchmark.take() {
            run.mark_finished();
        }
        self.bench_running = false;
        self.bench_progress = None;
        if let Some((rows, stamp)) = receipts {
            self.set_bench_receipts(rows, stamp);
        }
        self.status_notice = Some(notice);
        cx.notify();
        true
    }

    fn set_bench_receipts(&mut self, rows: Vec<StoredBenchReceipt>, stamp: BenchStoreStamp) {
        self.bench_receipts = rows;
        self.bench_store_stamp = Some(stamp);
        self.bench_receipts_loaded = true;
    }
}

impl WorkspaceWindow {
    fn bench_store_stamp(&self) -> BenchStoreStamp {
        let store = BenchStore::new(&self.service.data_dir());
        (
            file_stamp(&store.receipts_dir()),
            file_stamp(&store.submissions_index_path()),
        )
    }

    fn fresh_bench_receipts(&self) -> (Vec<StoredBenchReceipt>, BenchStoreStamp) {
        let rows = self.service.benchmark_list_receipts().unwrap_or_default();
        (rows, self.bench_store_stamp())
    }

    fn sync_benchmark_receipts_from_store(&self, force: bool, cx: &mut Context<Self>) {
        let live_stamp = self.bench_store_stamp();
        let ent = local_ui_entity(&self.window_id, cx);
        let ui = ent.read(cx);
        if force || !ui.bench_receipts_loaded || ui.bench_store_stamp != Some(live_stamp) {
            let loaded = self.service.benchmark_list_receipts().unwrap_or_default();
            ent.update(cx, |state, _| state.set_bench_receipts(loaded, live_stamp));
        }
    }

    fn start_local_benchmark_run(
        &mut self,
        suite_str: &'static str,
        endpoint_override: String,
        model_override: String,
        cx: &mut Context<Self>,
    ) {
        let door_port = self.host_readonly.read(cx).host.door_port;
        let endpoint = if endpoint_override.trim().is_empty() {
            format!("http://127.0.0.1:{door_port}")
        } else {
            endpoint_override.trim().to_owned()
        };
        if !is_strict_loopback_bench_url(&endpoint) {
            return self.set_local_status_notice(
                format!(
                    "Refused non-loopback benchmark endpoint '{endpoint}'. \
                     Benchmarks only connect to 127.0.0.1, localhost, or [::1]."
                ),
                cx,
            );
        }
        let suite = BenchSuiteKind::parse(suite_str).unwrap_or(BenchSuiteKind::SpeedMem);
        let ent = local_ui_entity(&self.window_id, cx);
        let next_gen = ent.update(cx, |state, _| state.next_benchmark_run());
        let req = BenchmarkRunRequest {
            suite,
            endpoint: endpoint.clone(),
            model_id: model_override,
            display_name: None,
            runtime_engine: "Local server".into(),
            api_key: None,
        };
        let (handle, rx) = match self.service.benchmark_start_run(next_gen, req) {
            Ok(pair) => pair,
            Err(err) => return self.set_local_status_notice(err.to_string(), cx),
        };
        self.update_local_ui(cx, |s| {
            s.active_benchmark = Some(handle);
            s.bench_running = true;
            s.bench_progress = None;
            s.status_notice = Some(format!(
                "Running deterministic suite '{}' against {} (loopback only, 0 bytes out)…",
                suite.id(),
                endpoint
            ));
        });

        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak_self, cx| {
            let mut receipts = None;
            let notice = loop {
                match rx.recv().await {
                    Ok(BenchmarkRunEvent::Progress(progress)) => {
                        let keep = weak_ent
                            .update(cx, |state, cx| {
                                if state.benchmark_gen != next_gen {
                                    return false;
                                }
                                state.bench_progress = Some(progress);
                                cx.notify();
                                true
                            })
                            .unwrap_or(false);
                        let _ = weak_self.update(cx, |_, cx| cx.notify());
                        if !keep {
                            return;
                        }
                    }
                    Ok(BenchmarkRunEvent::Completed(stored)) => {
                        let payload = &stored.verification.payload;
                        receipts = weak_self
                            .update(cx, |this, _| this.fresh_bench_receipts())
                            .ok();
                        break format!(
                            "Saved Ed25519-signed receipt for {}: {} (sha256:{:.12}).",
                            payload.model.display_name,
                            payload.metrics.headline_value,
                            stored.envelope.payload_sha256
                        );
                    }
                    Ok(BenchmarkRunEvent::Cancelled) => break "Benchmark cancelled.".into(),
                    Ok(BenchmarkRunEvent::Failed(msg)) => {
                        break format!("Benchmark stopped: {msg}");
                    }
                    Err(_) => break "Benchmark stopped unexpectedly.".into(),
                }
            };
            let matched = weak_ent
                .update(cx, |state, cx| {
                    state.finish_benchmark_run(next_gen, notice, receipts, cx)
                })
                .unwrap_or(false);
            if matched {
                let _ = weak_self.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    fn cancel_local_benchmark_run(&mut self, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |state| {
            state.next_benchmark_run();
            state.bench_running = false;
            state.bench_progress = None;
            state.status_notice = Some("Cancelled active loopback benchmark.".into());
        });
    }

    fn cancel_benchmark_submit(&mut self, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |state| {
            state.next_benchmark_submit();
            state.bench_pending_submit_preview = None;
            state.status_notice = Some("Cancelled opt-in benchmark receipt submission.".into());
        });
    }

    fn reject_benchmark_submit(&self, notice: impl Into<String>, cx: &mut Context<Self>) {
        self.update_local_ui(cx, |state| {
            state.bench_pending_submit_preview = None;
            state.status_notice = Some(notice.into());
        });
    }

    fn stored_benchmark_receipt(&self, rid: &str) -> Option<StoredBenchReceipt> {
        self.service
            .benchmark_list_receipts()
            .ok()?
            .into_iter()
            .find(|item| item.envelope.payload_sha256 == rid)
    }

    fn confirm_submit_benchmark_receipt(&mut self, payload_sha256: String, cx: &mut Context<Self>) {
        self.ensure_local_session_policy_observer(cx);
        let Ok(live_snap) = self.service.snapshot() else {
            return self.reject_benchmark_submit("Could not read live Cloak session snapshot.", cx);
        };
        if live_snap.locked {
            return self.reject_benchmark_submit(
                "Unlock Cloak before submitting a signed benchmark receipt.",
                cx,
            );
        }
        if !direct_downloads_allowed(
            live_snap.security_profile,
            live_snap.offline_session_enforced,
        ) || !self.require_local_downloads_allowed(cx)
        {
            return self.reject_benchmark_submit(
                "Opt-in benchmark submission requires Cloud allowed (Private cloud) with Offline Session off.",
                cx,
            );
        }
        let Some(receipt) = self.stored_benchmark_receipt(&payload_sha256) else {
            return self
                .reject_benchmark_submit("Benchmark receipt is no longer present on disk.", cx);
        };
        if receipt.submission.is_some() {
            return self
                .reject_benchmark_submit("This benchmark receipt was already submitted.", cx);
        }
        match verify_envelope(&receipt.envelope) {
            Ok(verified)
                if is_cloak_signed(verified.signer_key_id.as_deref(), &verified.evidence_tier) => {}
            Ok(_) => {
                return self.reject_benchmark_submit(
                    "Submission blocked: receipt is missing a verified Cloak Ed25519 signature.",
                    cx,
                );
            }
            Err(err) => {
                return self.reject_benchmark_submit(
                    format!(
                        "Submission blocked: receipt signature check failed ({}).",
                        redact_diagnostic_text(&err.to_string())
                    ),
                    cx,
                );
            }
        }

        let start_epoch = live_snap.policy_epoch;
        let start_svc_gen = live_snap.service_generation;
        let ent = local_ui_entity(&self.window_id, cx);
        let next_gen = ent.update(cx, |state, _| state.next_benchmark_submit());
        let submission = self
            .service
            .benchmark_submit_receipt(next_gen, &payload_sha256, None);
        let (handle, rx) = match submission {
            Ok(pair) => pair,
            Err(err) => {
                return self.reject_benchmark_submit(redact_diagnostic_text(&err.to_string()), cx);
            }
        };
        self.update_local_ui(cx, |s| {
            s.active_bench_submit = Some(handle);
            s.bench_pending_submit_preview = None;
            s.status_notice =
                Some("Submitting Ed25519 JCS signed benchmark receipt to regents.sh…".into());
        });

        let weak_ent = ent.downgrade();
        cx.spawn(async move |weak_self, cx| {
            let result = rx.recv().await;
            let _ = weak_self.update(cx, |this, cx| {
                let Some(ent) = weak_ent.upgrade() else {
                    return;
                };
                if ent.read(cx).bench_submit_gen != next_gen {
                    return;
                }
                let posture_ok = this.service.snapshot().is_ok_and(|p| {
                    !p.locked
                        && p.policy_epoch == start_epoch
                        && p.service_generation == start_svc_gen
                        && direct_downloads_allowed(p.security_profile, p.offline_session_enforced)
                });
                let fresh_receipts = posture_ok.then(|| this.fresh_bench_receipts());
                ent.update(cx, |s, cx| {
                    if let Some(mut h) = s.active_bench_submit.take() {
                        h.mark_finished();
                    }
                    let Some((fresh, stamp)) = fresh_receipts else {
                        s.status_notice = Some(
                            "Submission outcome discarded after privacy or lock change.".into(),
                        );
                        cx.notify();
                        return;
                    };
                    s.set_bench_receipts(fresh, stamp);
                    s.status_notice = Some(match result {
                        Ok(Ok(sub)) => {
                            let safe_link = safe_permalink(&sub.permalink)
                                .unwrap_or("permalink omitted (invalid URL)");
                            format!(
                                "Submitted Ed25519-signed receipt ({}) — {safe_link}",
                                sub.id
                            )
                        }
                        Ok(Err(msg)) => {
                            format!("Submission stopped: {}", redact_diagnostic_text(&msg))
                        }
                        Err(_) => "Submission cancelled.".into(),
                    });
                    cx.notify();
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn is_live_locked(&self, cx: &Context<Self>) -> bool {
        self.session.read(cx).locked || self.service.snapshot().map_or(true, |s| s.locked)
    }

    fn benchmark_error(&mut self, action: &str, err: BenchError, cx: &mut Context<Self>) {
        let reason = redact_diagnostic_text(&err.to_string());
        self.set_local_status_notice(format!("{action}: {reason}"), cx);
    }

    fn export_benchmark_receipt(&mut self, rid: &str, cx: &mut Context<Self>) {
        if self.is_live_locked(cx) || self.is_any_break_ui_active(cx) {
            return self.set_local_status_notice(
                "Unlock Cloak before exporting benchmark receipts.".into(),
                cx,
            );
        }
        let short: String = rid
            .chars()
            .filter(char::is_ascii_hexdigit)
            .take(12)
            .collect();
        let stem = if short.is_empty() { "receipt" } else { &short };
        let dest = self
            .service
            .data_dir()
            .join("benchmarks")
            .join("exports")
            .join(format!("bench-{stem}.json"));
        match self
            .service
            .benchmark_export_receipt_to_file(rid, &dest)
            .and_then(|path| Ok((path, self.service.benchmark_export_receipt_json(rid)?)))
        {
            Ok((path, json)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(json));
                self.set_local_status_notice(
                    format!(
                        "Exported verified JSON receipt to {} and copied to clipboard.",
                        path.display()
                    ),
                    cx,
                );
            }
            Err(e) => self.benchmark_error("Export failed", e, cx),
        }
    }

    fn delete_benchmark_receipt(&mut self, rid: &str, cx: &mut Context<Self>) {
        if self.is_live_locked(cx) || self.is_any_break_ui_active(cx) {
            return self.set_local_status_notice(
                "Unlock Cloak before deleting benchmark receipts.".into(),
                cx,
            );
        }
        local_ui_entity(&self.window_id, cx).update(cx, |s, _| {
            if s.active_bench_submit
                .as_ref()
                .is_some_and(|h| h.payload_sha256 == rid)
            {
                s.next_benchmark_submit();
            }
        });
        match self.service.benchmark_delete_receipt(rid) {
            Ok(()) => {
                let (fresh, stamp) = self.fresh_bench_receipts();
                self.update_local_ui(cx, |s| {
                    s.bench_receipts = fresh;
                    s.bench_store_stamp = Some(stamp);
                    if s.bench_pending_submit_preview
                        .as_ref()
                        .is_some_and(|p| p.payload_sha256 == rid)
                    {
                        s.bench_pending_submit_preview = None;
                    }
                    s.status_notice = Some("Deleted benchmark receipt from disk.".into());
                });
            }
            Err(e) => self.benchmark_error("Delete failed", e, cx),
        }
    }

    fn preview_benchmark_submit(&mut self, rid: &str, cx: &mut Context<Self>) {
        if self.is_live_locked(cx) {
            return self.set_local_status_notice(
                "Unlock Cloak before preparing an opt-in benchmark submission.".into(),
                cx,
            );
        }
        if !self.require_local_downloads_allowed(cx) {
            return;
        }
        if self
            .stored_benchmark_receipt(rid)
            .is_some_and(|r| r.submission.is_some())
        {
            return self.set_local_status_notice(
                "This benchmark receipt was already submitted.".into(),
                cx,
            );
        }
        match self.service.benchmark_preview_submission(rid, None) {
            Ok(preview) => {
                if !is_cloak_signed(preview.signer_key_id.as_deref(), &preview.evidence_tier) {
                    return self.set_local_status_notice(
                        "Cannot submit an unsigned or unverified benchmark receipt.".into(),
                        cx,
                    );
                }
                self.update_local_ui(cx, |s| s.bench_pending_submit_preview = Some(preview));
            }
            Err(e) => self.benchmark_error("Could not prepare submission preview", e, cx),
        }
    }

    fn render_bench_submit_confirm_card(
        &self,
        preview: BenchmarkSubmitPreview,
        submitting: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let sha_confirm = preview.payload_sha256;
        let signer_lbl = preview
            .signer_key_id
            .as_deref()
            .map(|k| format!("ed25519:{k:.16}"))
            .unwrap_or_else(|| "unsigned".into());
        let json_preview: String = preview.canonical_json_pretty.chars().take(1200).collect();
        UiSurface::titled_card(
            "bench-submit-confirm-card",
            format!(
                "Confirm Opt-In Submission · {} ({})",
                preview.model_name, preview.suite_id
            ),
            Some(
                format!(
                    "Destination: {} · {} · {} · signer {}",
                    preview.destination_url,
                    Format::bytes(preview.bytes_to_send as u64),
                    preview.evidence_tier,
                    signer_lbl
                )
                .into(),
            ),
            None,
            cx,
        )
        .child(Btn::pair(
            Btn::v_primary(
                "bench-submit-confirm-send",
                Format::pick(submitting, "Submitting…", "Confirm & Submit Signed Receipt"),
                submitting,
                move |this, cx| this.confirm_submit_benchmark_receipt(sha_confirm.clone(), cx),
                cx,
            ),
            Btn::v_ghost(
                "bench-submit-confirm-cancel",
                "Cancel",
                |this, cx| this.update_local_ui(cx, |s| s.bench_pending_submit_preview = None),
                cx,
            ),
        ))
        .child(
            UiSurface::inset_text(json_preview, true, cx)
                .id("bench-submit-json-preview")
                .max_h(px(140.))
                .overflow_y_scroll(),
        )
    }

    fn open_bench_receipt_details(
        &self,
        r: BenchmarkReceiptRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = cx.entity();
        let ui = local_ui_entity(&self.window_id, cx);
        window.open_sheet(cx, move |sheet, window, cx| {
            let ws = workspace.read(cx);
            let session = ws.session.read(cx);
            let ui = ui.read(cx);
            let live = ui
                .bench_receipts
                .iter()
                .find(|item| item.envelope.payload_sha256 == r.id);
            let submitted = r.submitted || live.is_some_and(|item| item.submission.is_some());
            let read_only = !r.is_live
                || live.is_none()
                || ws.is_any_break_ui_active(cx)
                || session.locked
                || ui.active_bench_submit.is_some();
            let allowed = direct_downloads_allowed(
                session.security_profile,
                session.offline_session_enforced,
            );
            let submit_id = r.id.clone();
            let delete_id = r.id.clone();
            let name = r.model_name.clone();
            let submit = Btn::of(
                format!("bench-submit-{}", r.id),
                Format::pick(submitted, "Submitted", "Submit (Opt-in)"),
                Btn::Primary,
                read_only || submitted || !allowed || !r.verified_signature,
                window.listener_for(&workspace, move |this, _, window, cx| {
                    window.close_sheet(cx);
                    this.preview_benchmark_submit(&submit_id, cx);
                }),
            );
            let delete = Btn::of(
                format!("bench-delete-{}", r.id),
                "Delete",
                Btn::Danger,
                read_only,
                window.listener_for(&workspace, move |_, _, window, cx| {
                    confirm_receipt_delete(&delete_id, &name, window, cx);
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
                .child(receipt_badge(&r, cx))
                .child(UiSurface::selectable_mono(
                    "bench-detail-sha",
                    &r.sha256_short,
                    cx,
                ))
                .when_some(r.signer_key_short.as_deref(), |el, signer| {
                    el.child(UiSurface::selectable_mono(
                        "bench-detail-signer",
                        signer,
                        cx,
                    ))
                })
                .when_some(receipt_link(&r), |el, url| {
                    el.child(UiSurface::selectable_text("bench-detail-link", url, cx))
                })
                .child(UiSurface::divider(cx))
                .child(UiSurface::quiet(note, cx))
                .child(submit);
            sheet
                .title("Benchmark receipt")
                .size(window.viewport_size().width.min(px(384.)))
                .child(details)
                .footer(delete)
        });
    }

    /// Pillar 1, Page 2: `Local -> Benchmarks`.
    pub(crate) fn render_local_benchmarks_page(
        &self,
        narrow_320: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.ensure_local_session_policy_observer(cx);
        let sess = self.session.read(cx).clone();
        let door_port = self.host_readonly.read(cx).host.door_port;
        self.sync_benchmark_receipts_from_store(false, cx);
        let ui_ent = local_ui_entity(&self.window_id, cx);
        let break_mode = self.break_ui_mode(cx);
        let ui = ui_ent.read(cx);
        let (suite, running, bench_scroll) =
            (ui.bench_suite, ui.bench_running, ui.bench_scroll.clone());
        let progress = ui.bench_progress.clone();
        let submit_preview = ui.bench_pending_submit_preview.clone();
        let submitting = ui.active_bench_submit.is_some();
        let endpoint = ui.bench_endpoint_input.clone();
        let model = ui.bench_model_input.clone();
        let inputs = v_flex()
            .w(px(300.))
            .max_w_full()
            .gap_1()
            .when_some(endpoint.as_ref(), |col, input| {
                col.child(Input::new(input).id("bench-endpoint-input").w_full())
            })
            .when_some(model.as_ref(), |col, input| {
                col.child(Input::new(input).id("bench-model-input").w_full())
            });
        let live_rows: Vec<BenchmarkReceiptRow> = ui
            .bench_receipts
            .iter()
            .map(stored_receipt_to_row)
            .collect();
        let hw = detect_host_hardware();
        let submit_allowed = !sess.locked
            && direct_downloads_allowed(sess.security_profile, sess.offline_session_enforced);
        let receipts = benchmark_receipts_for_mode(&live_rows, break_mode);
        let read_only = sess.locked || break_mode != BreakUiMode::Normal;

        UiSurface::scroll_pane("local-benchmarks-page")
            .child(
                PageHeader::new("Local Benchmarks")
                    .subtitle(format!(
                        "{} · {} GB RAM · 0 bytes out during benchmark · Ed25519 JCS signed receipts",
                        hw.gpu_backend, hw.ram_gib
                    ))
                    .posture("Loopback only · 0 bytes out", PrivacyBadgeTone::LocalOnly)
                    .right(Btn::v_ghost(
                        "bench-refresh-receipts",
                        "Refresh",
                        |this, cx| {
                            this.sync_benchmark_receipts_from_store(true, cx);
                            cx.notify();
                        },
                        cx,
                    ))
                    .render(cx),
            )
            .when_some(submit_preview.filter(|_| submit_allowed), |el, preview| {
                el.child(self.render_bench_submit_confirm_card(preview, submitting, cx))
            })
            .when(submitting, |el| {
                el.child(UiSurface::titled_card(
                    "bench-submit-inflight-card",
                    "Submitting Ed25519-Signed Benchmark Receipt…",
                    Some(
                        "Sending canonical JCS metrics to \
                         https://regents.sh/api/v1/cloak/benchmarks \
                         (strictly opt-in; zero prompts or secrets)."
                            .into(),
                    ),
                    Some(
                        Btn::view(
                            "bench-submit-abort-btn",
                            "Cancel Submission",
                            Btn::Danger,
                            false,
                            |this, cx| this.cancel_benchmark_submit(cx),
                            cx,
                        )
                        .into_any_element(),
                    ),
                    cx,
                ))
            })
            .child(UiSurface::group_rows(
                "benchmarks-controls-group",
                [
                    self.local_choice_row(
                        "Deterministic Suite",
                        "speed-mem-v1 (prompt-512 / max-256 / temp-0) or tool-call-v1 (12 strict JSON cases).",
                        (
                            "bench-suite",
                            &[("speed-mem-v1", "speed-mem-v1"), ("tool-call-v1", "tool-call-v1")],
                            suite,
                        ),
                        |st, s| st.bench_suite = s,
                        cx,
                    ),
                    Row::sub(
                        "Loopback Target & Optional Model ID",
                        format!(
                            "Defaults to http://127.0.0.1:{door_port} and /v1/models auto-discovery. \
                             Non-loopback URLs are rejected."
                        ),
                        inputs,
                        cx,
                    ),
                    Row::sub(
                        "Run Local Loopback Benchmark",
                        "Connects strictly to 127.0.0.1, localhost, or [::1]. \
                         Signs receipts offline with Ed25519 over canonical JCS.",
                        UiSurface::row_wrap()
                            .child(Btn::v_primary(
                                "bench-run-local-btn",
                                Format::pick(running, "Running…", "Run Benchmark"),
                                running,
                                move |this, cx| {
                                    let ep = read_input_raw(&endpoint, cx);
                                    let model_id = read_input_raw(&model, cx);
                                    this.start_local_benchmark_run(suite, ep, model_id, cx);
                                },
                                cx,
                            ))
                            .when(running, |row| {
                                row.child(Btn::view(
                                    "bench-cancel-local-btn",
                                    "Cancel",
                                    Btn::Danger,
                                    false,
                                    |this, cx| this.cancel_local_benchmark_run(cx),
                                    cx,
                                ))
                            }),
                        cx,
                    ),
                ],
                cx,
            ))
            .when_some(progress, |el, prog| {
                let frac = if prog.total_units > 0 {
                    (prog.completed_units as f32 / prog.total_units as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let pct_label = format!("{}%", (frac * 100.0).round() as u32);
                let mut detail = format!("{}/{} units", prog.completed_units, prog.total_units);
                if let Some(tps) = prog.live_tok_per_sec.filter(|v| v.is_finite()) {
                    detail.push_str(&format!(" · {tps:.1} tok/s"));
                }
                if let Some(ttft) = prog.live_ttft_ms {
                    detail.push_str(&format!(" · TTFT {ttft} ms"));
                }
                if let Some(passed) = prog.cases_passed {
                    detail.push_str(&format!(" · {passed} passed"));
                }
                el.child(
                    UiSurface::card("bench-live-progress-card", cx).child(
                        ProgressRow::new(
                            format!("Live Loopback Benchmark · {}", prog.stage),
                            frac,
                            pct_label,
                        )
                        .subtitle(detail)
                        .render(cx),
                    ),
                )
            })
            .when(sess.locked, |el| {
                el.child(
                    PostureBanner::new(
                        NoticeTone::SecurityOrange,
                        "Cloak is locked — receipt export, delete, and opt-in submission paused",
                    )
                    .body(
                        "Unlock Cloak to export, delete, or submit Ed25519-signed benchmark \
                         receipts.",
                    )
                    .render(cx),
                )
            })
            .when(!sess.locked && !submit_allowed, |el| {
                el.child(render_inline_mode_switch_bar(
                    "bench-submit-mode-switch",
                    Format::pick(
                        sess.security_profile == SecurityProfile::AnonCloud,
                        "Opt-in benchmark submission (requires Private cloud; paused under Anonymous cloud)",
                        "Opt-in benchmark receipt submission",
                    ),
                    sess.security_profile,
                    sess.offline_session_enforced,
                    cx,
                ))
            })
            .child(UiSurface::section_header(
                format!(
                    "Signed Ed25519 JCS Receipts ({})",
                    Format::plural(receipts.len(), "receipt", "receipts")
                ),
                Some(
                    "Canonical JCS payloads verified with SHA-256 + Ed25519 before any export \
                     or opt-in upload."
                        .into(),
                ),
                cx,
            ))
            .child(render_virtual_or_empty(
                receipts,
                (
                    "bench-receipts-empty",
                    "No benchmark receipts recorded yet",
                    "Run speed-mem-v1 or tool-call-v1 against a local loopback server to create a signed receipt.",
                    None,
                ),
                "bench-receipts-virtual",
                (if narrow_320 { 156.0 } else { 92.0 }, 360.0),
                &bench_scroll,
                cx,
                move |_this, r, _ix, window, cx| {
                    render_bench_receipt_row(r, narrow_320, read_only, window, cx)
                },
            ))
            .when(live_rows.is_empty() && break_mode == BreakUiMode::Normal, |el| {
                el.child(UiSurface::quiet(
                    "Stored receipts live in <data_dir>/benchmarks/receipts/ with owner-only 0600 permissions.",
                    cx,
                ))
            })
    }
}

fn receipt_link(r: &BenchmarkReceiptRow) -> Option<&str> {
    r.permalink.as_deref().and_then(safe_permalink)
}

fn receipt_badge(r: &BenchmarkReceiptRow, cx: &App) -> Div {
    let (label, tone) = if r.verified_signature {
        ("Ed25519 Verified", PrivacyBadgeTone::LocalOnly)
    } else if r.evidence_tier == "self_reported" {
        ("Unsigned", PrivacyBadgeTone::Caution)
    } else {
        ("Signature invalid", PrivacyBadgeTone::Caution)
    };
    StatusPill::privacy(label, tone, cx)
}

fn render_bench_receipt_row(
    r: &BenchmarkReceiptRow,
    narrow_320: bool,
    read_only: bool,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) -> Stateful<Div> {
    let rid = &r.id;
    let focus = window.use_keyed_state(format!("bench-more-focus-{rid}"), cx, |_, cx| {
        cx.focus_handle()
    });
    let focus = focus.read(cx).clone();
    let workspace = cx.entity();
    let export_id = rid.clone();
    let export_disabled = read_only || !r.is_live;
    let link = receipt_link(r).map(str::to_owned);
    let more = Button::new(format!("bench-more-{rid}"))
        .xsmall()
        .ghost()
        .label("More")
        .track_focus(&focus)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, _| {
            let id = export_id.clone();
            menu.action_context(focus.clone())
                .when_some(link.clone(), |menu, url| {
                    menu.item(
                        PopupMenuItem::new("Copy Link").on_click(window.listener_for(
                            &workspace,
                            move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                                this.set_local_status_notice("Copied benchmark link.".into(), cx);
                            },
                        )),
                    )
                })
                .item(
                    PopupMenuItem::new("Export JSON")
                        .disabled(export_disabled)
                        .on_click(window.listener_for(&workspace, move |this, _, _, cx| {
                            this.export_benchmark_receipt(&id, cx);
                        })),
                )
        });

    let receipt = r.clone();
    vrow_line(
        format!("bench-row-{rid}"),
        format!(
            "{} · {}",
            Format::end_truncate(&r.model_name, if narrow_320 { 24 } else { 52 }),
            r.suite
        ),
        Format::end_truncate(&r.headline, if narrow_320 { 32 } else { 72 }),
        UiSurface::row_wrap()
            .child(receipt_badge(r, cx))
            .child(Btn::act(
                format!("bench-details-{rid}"),
                "Details",
                Btn::Primary,
                cx.listener(move |this, _, window, cx| {
                    this.open_bench_receipt_details(receipt.clone(), window, cx);
                }),
            ))
            .child(more),
        cx,
    )
}

fn confirm_receipt_delete(
    rid: &str,
    model_name: &str,
    window: &mut Window,
    cx: &mut Context<WorkspaceWindow>,
) {
    let workspace = cx.entity();
    let id = rid.to_owned();
    let title = format!(
        "Delete the receipt for {}?",
        Format::end_truncate(model_name, 48)
    );
    window.open_dialog(cx, move |dialog, window, _| {
        let id = id.clone();
        ConfirmSheet::dialog(dialog, title.clone(), 420.0)
            .close_button(false)
            .child("This permanently deletes the local receipt. It won’t remove any submitted results.")
            .footer(Btn::pair(
                Btn::primary("bench-delete-cancel", "Cancel", false, |_, window, cx| {
                    window.close_dialog(cx);
                }),
                Btn::act(
                    "bench-delete-confirm",
                    "Delete receipt",
                    Btn::Danger,
                    window.listener_for(&workspace, move |this, _, window, cx| {
                        window.close_dialog(cx);
                        window.close_sheet(cx);
                        this.delete_benchmark_receipt(&id, cx);
                    }),
                ),
            ))
    });
}
