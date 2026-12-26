//! Pure-UI GPUI SEAL Sepolia Private Rail (`Polylog-Labs/seal-mono-repo`).
//! All disk state, binary verification, prover lease, and confined `seal-cli` execution
//! live in `cloak_desktop_service::domains::wallet_review::seal_backend`.

use std::future::Future;

use cloak_core::seal::{
    BACKUP_WARNING, SEAL_MAINNET_AUDITED, SECURITY_DISCLOSURE, SEPOLIA_CHAIN_ID, SEPOLIA_POOL,
    SEPOLIA_RFQ_ADAPTER, SealAction, SealAddressSummary, SealBalanceSnapshot,
    registry_snapshot_with_reserved, validate_seal_address,
};
use cloak_core::seal_exec::SealSignerStatus;
use cloak_desktop_service::domains::wallet_review::{
    private_funds_policy::SealBackupGate,
    seal_backend::{
        ResolvedSealBinary, SEAL_PACK_ID, SealBoundQuote, SealJob, SealJobOutcome, SealQuoteKind,
        SealRailDiskState, backup_gate_for, cancel_active, cancel_work_dir, confinement_summary,
        deployment_id, execute_seal_job, fmt_atomic, host_ram_bytes, load_disk, pos_label,
        seal_fence, strip_sha,
    },
};
use cloak_pack_private_crypto::seal::{
    SealQuoteDisplayKind, count_recovery_words, find_convertible_position_pairs,
    format_quote_ready, format_recipient_validation, is_incoming_payment,
};
use cloak_ui_kit::{
    BreakUiMode, Btn, CopySecretButton, FormPageBuilder, Format, MetricItem, NoticeTone, Row,
    SectionTabs, UiSurface, WindowStore,
};
use gpui_kit::component::{button::Button, input::InputState};
use gpui_kit::*;

use crate::spheres::shared_integration::{readout_row, wipe_opt_secret, wipe_secret_string};
use crate::workspace::WorkspaceWindow;

use super::break_ui::seal_preview;
use super::models::mask_if_shielded;
use super::rail_panels::RailPanel;
use super::rail_panels::funds_session_open;
use super::shell::indexed_strip;
use super::state::{
    InputBinder, PrivateFundsUiState, copy_owned_secret_to_clipboard, ensure_rail_inputs,
    parse_nonzero_evm_addr, parse_positive_decimal_units, replace_secret, sync_indexed_inputs,
    update_window_state, with_window_state,
};

const S_AMT: usize = 0;
const S_RECIP: usize = 1;
const S_PIN: usize = 2;
const S_WORDS: usize = 3;

const SEAL_SPECS: [(&str, usize, bool, &str); 4] = [
    ("Exact amount (e.g. 0.05 or 25.00)…", 48, false, ""),
    (
        "SEAL_… (1,758 letters) or 0x… Sepolia address…",
        1_820,
        false,
        "",
    ),
    ("64-hex SHA-256 pin for local seal binary…", 80, false, ""),
    (
        "24 recovery words (for restore only — wiped on lock)…",
        512,
        true,
        "",
    ),
];

const SEAL_TABS: &[(SealTab, &str)] = &[
    (SealTab::Overview, "Overview"),
    (SealTab::DepositEarn, "Deposit & Earn"),
    (SealTab::SendSwap, "Send & Swap"),
    (SealTab::Backup, "Backup & Recovery"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SealTab {
    #[default]
    Overview,
    DepositEarn,
    SendSwap,
    Backup,
}

fn on_seal_edit(s: &mut PrivateFundsUiState, idx: usize, v: String) {
    match idx {
        S_AMT if s.seal.drafts[S_AMT] != v => {
            s.seal.drafts[S_AMT] = v;
            s.seal.invalidate_staged();
        }
        S_RECIP if s.seal.drafts[S_RECIP] != v => {
            let t = v.trim();
            s.seal.recipient_validation = (t.starts_with("SEAL_") || t.len() > 64)
                .then(|| validate_seal_address(t).map_err(|e| e.message));
            s.seal.drafts[S_RECIP] = v;
            s.seal.invalidate_staged();
        }
        S_PIN => s.seal.drafts[S_PIN] = v,
        S_WORDS => replace_secret(&mut s.seal.drafts[S_WORDS], v, 512),
        _ => {}
    }
}

#[derive(Clone, Default)]
pub(super) struct SealUiState {
    tab: SealTab,
    selected_pos_idx: usize,
    convert_pair_idx: usize,
    send_direct_final: bool,
    disk_load_started: bool,
    disk: SealRailDiskState,
    resolved_binary: Option<ResolvedSealBinary>,
    binary_note: Option<String>,
    signer: Option<SealSignerStatus>,
    balances: Option<SealBalanceSnapshot>,
    own_seal_address: Option<String>,
    one_time_recovery_words: Option<String>,
    quote: Option<SealBoundQuote>,
    last_dry_run_summary: Option<String>,
    last_payment_file: Option<String>,
    last_rfq_precommitment: Option<String>,
    recipient_validation: Option<Result<SealAddressSummary, String>>,
    drafts: [String; 4],
    inputs: Option<[Entity<InputState>; 4]>,
    pub(super) pending_sync_inputs: bool,
    active_job: Option<(u64, &'static str)>,
    active_is_network: bool,
}

impl Drop for SealUiState {
    fn drop(&mut self) {
        self.clear_secrets();
    }
}

impl SealUiState {
    pub(super) fn clear_secrets(&mut self) {
        wipe_opt_secret(&mut self.one_time_recovery_words);
        wipe_secret_string(&mut self.drafts[S_WORDS]);
    }
    pub(super) fn cancel_in_flight(&mut self) {
        (self.active_job, self.active_is_network) = (None, false);
    }
    pub(super) fn cancel_network_only(&mut self) {
        cancel_active(true);
        self.invalidate_staged();
        if self.active_is_network {
            self.cancel_in_flight();
        }
    }
    pub(super) fn teardown(&mut self, hard: bool) {
        cancel_active(!hard);
        self.cancel_in_flight();
        self.clear_secrets();
        self.invalidate_staged();
        (self.last_rfq_precommitment, self.last_payment_file) = (None, None);
        self.pending_sync_inputs = true;
        if hard {
            (self.disk_load_started, self.balances, self.own_seal_address) = (false, None, None);
            (self.signer, self.resolved_binary) = (None, None);
            (self.binary_note, self.recipient_validation) = (None, None);
            self.drafts[S_AMT].clear();
            self.drafts[S_RECIP].clear();
        }
    }
    fn invalidate_staged(&mut self) {
        (self.quote, self.last_dry_run_summary) = (None, None);
    }
    fn create_inputs(&mut self, mut b: InputBinder<'_, '_>) -> Vec<Subscription> {
        self.inputs = Some(b.indexed(&SEAL_SPECS, &self.drafts, on_seal_edit));
        b.finish()
    }
}

pub(super) fn sync_seal_inputs(w: &mut Window, cx: &mut Context<WorkspaceWindow>, wid: &str) {
    sync_indexed_inputs(w, cx, wid, |s| {
        (
            &mut s.seal.pending_sync_inputs,
            s.seal.inputs.as_ref(),
            &s.seal.drafts,
        )
    });
}

fn set_some<T>(dst: &mut Option<T>, src: Option<T>) {
    if src.is_some() {
        *dst = src;
    }
}

fn apply_seal_outcome(
    s: &mut PrivateFundsUiState,
    out: SealJobOutcome,
    is_load: bool,
    stale: bool,
) {
    if let Some(d) = out.disk {
        s.preview.seal_backup_gate = backup_gate_for(&d, &deployment_id());
        s.seal.disk = d;
    }
    if out.binary.is_some() || is_load {
        (s.seal.resolved_binary, s.seal.binary_note) = (out.binary, out.binary_note);
    }
    set_some(&mut s.seal.signer, out.signer);
    set_some(&mut s.seal.balances, out.balances);
    set_some(&mut s.seal.own_seal_address, out.own_seal_address);
    if let Some(w) = out.recovery_words {
        wipe_opt_secret(&mut s.seal.one_time_recovery_words);
        s.seal.one_time_recovery_words = Some(w);
    }
    if out.quote.is_some() {
        s.seal.quote = out.quote;
    } else if stale {
        s.seal.quote = None;
    }
    set_some(&mut s.seal.last_dry_run_summary, out.dry_run_summary);
    set_some(&mut s.seal.last_payment_file, out.payment_file);
    set_some(&mut s.seal.last_rfq_precommitment, out.rfq_precommitment);
    if out.clear_words_draft {
        wipe_secret_string(&mut s.seal.drafts[S_WORDS]);
        s.seal.pending_sync_inputs = true;
    }
    if let Some(msg) = out.status_msg {
        s.set_status(msg);
    }
}

async fn recv_pick<T, E>(
    rx: impl Future<Output = Result<anyhow::Result<Option<T>>, E>>,
) -> Result<Option<T>, String> {
    rx.await.unwrap_or(Ok(None)).map_err(|e| e.to_string())
}

fn quote_ready_sub(q: &SealBoundQuote) -> String {
    let qv = fmt_atomic(&q.quoted_out_atomic, q.out_decimals);
    let mv = fmt_atomic(&q.min_out_atomic, q.out_decimals);
    let kind = match q.kind {
        SealQuoteKind::Deposit => SealQuoteDisplayKind::Deposit,
        SealQuoteKind::Convert => SealQuoteDisplayKind::Convert,
        SealQuoteKind::Withdraw => SealQuoteDisplayKind::Withdraw,
    };
    format_quote_ready(kind, &qv, &mv, &q.out_symbol)
}

impl WorkspaceWindow {
    fn run_seal_job(
        &self,
        job: SealJob,
        backup: Option<cloak_core::credentials::NewWalletBackup>,
        cx: &mut Context<Self>,
    ) {
        let is_load = matches!(job, SealJob::LoadDisk { .. });
        if !is_load && (self.service.is_fixture_mode() || self.is_any_break_ui_active(cx)) {
            return self.pf_update(cx, |s| {
                s.set_error("Leave preview or fixture mode before running live SEAL actions.")
            });
        }
        let Ok(snap0) = self.service.snapshot() else {
            return;
        };
        let (lbl, is_net, _) = job.meta();
        let fence_key = (snap0.service_generation, snap0.policy_epoch, is_net);
        if snap0.locked
            || !snap0.private_unlocked
            || (is_net && (!funds_session_open(&snap0) || !snap0.tor_available))
        {
            let m = Format::pick(
                is_net,
                "Unlock Private Funds and connect Tor before running SEAL network actions.",
                "Unlock Private Funds first.",
            );
            return self.pf_update(cx, |s| s.set_error(m));
        }
        let (ui_gen, seq) = with_window_state(cx, &self.window_id, |s| {
            if s.seal.active_job.is_some() {
                return (s.ui_generation, 0);
            }
            let seq = s.next_async_seq();
            s.seal.active_job = Some((seq, lbl));
            (s.seal.active_is_network, s.error_banner) = (is_net, None);
            (s.ui_generation, seq)
        });
        if seq == 0 {
            return;
        }
        cx.notify();

        let new_pk = job.is_export_backup().then(|| {
            cx.prompt_for_new_path(&self.service.data_dir(), Some("seal-sepolia-backup.json"))
        });
        let open_pk = job.open_prompt().map(|p| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(p.into()),
            })
        });
        let (svc, stale) = (self.service.clone(), job.marks_stale());
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let p_new = match new_pk {
                        Some(rx) => match recv_pick(rx).await? {
                            Some(p) => Some(p),
                            None => return Ok(None),
                        },
                        None => None,
                    };
                    let p_open = match open_pk {
                        Some(rx) => match recv_pick(rx).await?.and_then(|v| v.into_iter().next()) {
                            Some(p) => Some(p),
                            None => return Ok(None),
                        },
                        None => None,
                    };
                    execute_seal_job(svc, job, fence_key, p_new, p_open, backup).await
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                let valid = seal_fence(&this.service, fence_key).is_some();
                this.pf_update(cx, |s| {
                    let cleared = s.seal.active_job.take_if(|(q, _)| *q == seq).is_some();
                    if cleared {
                        s.seal.active_is_network = false;
                    }
                    if !cleared || s.ui_generation != ui_gen || !valid {
                        return;
                    }
                    match result {
                        Ok(Some(out)) => apply_seal_outcome(s, out, is_load, stale),
                        Ok(None) => {}
                        Err(err) => {
                            let refreshed = load_disk(&this.service.data_dir());
                            s.preview.seal_backup_gate =
                                backup_gate_for(&refreshed, &deployment_id());
                            s.seal.disk = refreshed;
                            s.set_error(err);
                        }
                    }
                });
            });
        })
        .detach();
    }

    fn seal_btn(
        &self,
        id: impl Into<ElementId>,
        lbl: impl Into<SharedString>,
        pri: bool,
        dis: bool,
        job: SealJob,
        cx: &Context<Self>,
    ) -> Button {
        let cb = cx.listener(move |t, _, w, cx| {
            if matches!(job, SealJob::ProvisionSigner) {
                crate::spheres::shared_integration::choose_new_wallet_backup(
                    &t.service,
                    &t.window_id,
                    "SEAL signer",
                    w,
                    cx,
                    |view, backup, cx| {
                        view.run_seal_job(SealJob::ProvisionSigner, Some(backup), cx)
                    },
                );
            } else {
                t.run_seal_job(job.clone(), None, cx);
            }
        });
        Btn::of(
            id,
            lbl,
            if pri { Btn::Primary } else { Btn::Ghost },
            dis,
            cb,
        )
    }

    fn seal_pair(
        &self,
        ttl: impl Into<SharedString>,
        sub: impl Into<SharedString>,
        l: (&'static str, &'static str, bool, SealJob),
        r: (&'static str, &'static str, bool, SealJob),
        cx: &Context<Self>,
    ) -> AnyElement {
        Row::sub(
            ttl,
            sub,
            Btn::pair(
                self.seal_btn(l.0, l.1, false, l.2, l.3, cx),
                self.seal_btn(r.0, r.1, true, r.2, r.3, cx),
            ),
            cx,
        )
    }

    fn seal_quote(
        &self,
        (ttl, hint): (String, &'static str),
        quote: Option<&SealBoundQuote>,
        (qb, eb): (
            (&'static str, &'static str, bool),
            (&'static str, &'static str, bool),
        ),
        mk: impl Fn(Option<String>) -> SealAction,
        cx: &Context<Self>,
    ) -> AnyElement {
        let sub = quote.map_or_else(|| hint.into(), quote_ready_sub);
        let min = Some(quote.map_or_else(String::new, |q| q.min_out_atomic.clone()));
        self.seal_pair(
            ttl,
            sub,
            (qb.0, qb.1, qb.2, SealJob::Exec(mk(None))),
            (eb.0, eb.1, eb.2, SealJob::Exec(mk(min))),
            cx,
        )
    }

    fn seal_copy(
        &self,
        id: &'static str,
        lbl: &'static str,
        sec: String,
        locked: bool,
        cx: &Context<Self>,
    ) -> Button {
        let cb = cx.listener(move |t, _, _, cx| {
            copy_owned_secret_to_clipboard(cx, &t.window_id, &t.service, &sec)
        });
        CopySecretButton::ephemeral(id, lbl, false, locked, cb)
    }

    fn seal_idx_bar(
        &self,
        prefix: &'static str,
        labels: Vec<(usize, String)>,
        active: usize,
        apply: fn(&mut SealUiState, usize),
        cx: &Context<Self>,
    ) -> Div {
        UiSurface::bar().children(labels.into_iter().map(|(idx, lbl)| {
            Btn::choice(
                format!("{prefix}-{idx}"),
                lbl,
                idx == active,
                cx.listener(move |t, _, _, cx| {
                    t.pf_update(cx, |s| {
                        apply(&mut s.seal, idx);
                        s.seal.invalidate_staged();
                    });
                }),
            )
        }))
    }

    pub(super) fn panel_seal_view(
        &self,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        use {SealAction as A, SealJob as J};
        let (st, sess) = (panel.state, panel.session);
        let mode = self.break_ui_mode(cx);
        let preview = mode != BreakUiMode::Normal;
        let pv = seal_preview(mode);
        let (sl, locked, busy) = (
            &st.seal,
            sess.private_locked(),
            st.seal.active_job.is_some() || preview,
        );
        let live_ok = !self.service.is_fixture_mode() && !preview;
        let net_ok = panel.policy.network_allowed && sess.tor_available && !locked;
        let h = st.privacy_shield_hidden || (locked && !preview);
        let reg =
            registry_snapshot_with_reserved(host_ram_bytes(), self.service.prover_reserved_bytes());
        let positions = &reg.pins.positions;
        let pos = &positions[sl.selected_pos_idx.min(positions.len().saturating_sub(1))];
        let disk = pv.as_ref().map_or(&sl.disk, |p| &p.disk);
        let backup_gate = pv
            .as_ref()
            .map_or(&st.preview.seal_backup_gate, |p| &p.backup_gate);
        let resolved_bin = pv
            .as_ref()
            .map_or(sl.resolved_binary.as_ref(), |p| p.resolved_binary.as_ref());
        let binary_note = pv
            .as_ref()
            .map_or(sl.binary_note.as_ref(), |p| p.binary_note.as_ref());
        let signer = pv
            .as_ref()
            .map_or(sl.signer.as_ref(), |p| p.signer.as_ref());
        let balances = pv
            .as_ref()
            .map_or(sl.balances.as_ref(), |p| p.balances.as_ref());
        let own_addr = pv.as_ref().map_or(sl.own_seal_address.as_deref(), |p| {
            p.own_seal_address.as_deref()
        });
        let dry_run = pv.as_ref().map_or(sl.last_dry_run_summary.as_ref(), |p| {
            p.last_dry_run_summary.as_ref()
        });
        let payment_file = pv.as_ref().map_or(sl.last_payment_file.as_ref(), |p| {
            p.last_payment_file.as_ref()
        });
        let rfq_pre = pv.as_ref().map_or(sl.last_rfq_precommitment.as_ref(), |p| {
            p.last_rfq_precommitment.as_ref()
        });
        let (has_bin, has_signer, suf) = (
            resolved_bin.is_some(),
            signer.is_some_and(|s| s.configured),
            reg.prover_memory.sufficient,
        );
        let ready_net = net_ok && live_ok && has_bin && has_signer && !busy;
        let ready_off = !locked && live_ok && has_bin && has_signer && !busy;
        let (mid, pick) = (Format::middle_truncate, Format::pick);

        let packs_hook = self
            .mount_runtime_packs_lifecycle_hook(cx)
            .into_any_element();
        let runtime_row = self.rail_runtime_status_row(st, cx);
        let pack_row = (sl.tab == SealTab::Overview)
            .then(|| self.render_inline_runtime_pack_row(SEAL_PACK_ID, "seal-pack", sess, cx));
        let own_qr_row = (sl.tab == SealTab::Overview)
            .then_some(own_addr)
            .flatten()
            .map(|own| {
                self.render_receive_qr_row(
                    "seal-own-address",
                    "Your Private SEAL Receive Address (SEAL_…)",
                    own,
                    panel,
                    cx,
                )
            });
        let tabs = SectionTabs::view_choices(
            "seal-tab",
            SEAL_TABS,
            sl.tab,
            |t, tab, cx| {
                t.pf_update(cx, |s| {
                    if s.seal.tab != tab {
                        s.seal.tab = tab;
                        s.seal.invalidate_staged();
                    }
                })
            },
            cx,
        );
        const MODES: &[(bool, &str)] = &[(false, "Reclaimable (7 days)"), (true, "Final Direct")];
        let send_mode_bar = (sl.tab == SealTab::SendSwap).then(|| {
            SectionTabs::view_choices(
                "seal-send-mode",
                MODES,
                sl.send_direct_final,
                |t, d, cx| {
                    t.pf_update(cx, |s| {
                        s.seal.send_direct_final = d;
                        s.seal.invalidate_staged();
                    })
                },
                cx,
            )
        });

        let cx: &Context<Self> = cx;
        let pri =
            |id: &str, l: &str, d, j| self.seal_btn(id.to_owned(), l.to_owned(), true, d, j, cx);
        let act =
            |id: &str, l: &str, d, j| self.seal_btn(id.to_owned(), l.to_owned(), false, d, j, cx);
        let (wid, need_sync, need_load, ws_weak) = (
            self.window_id.clone(),
            sl.pending_sync_inputs,
            !sl.disk_load_started && !locked && !busy && live_ok,
            cx.weak_entity(),
        );
        let mount = WindowStore::mount_hook(move |window, cx| {
            let _ = ws_weak.update(cx, |this, cx| {
                ensure_rail_inputs(window, cx, &wid, |st, b| {
                    st.seal.inputs.is_none().then(|| st.seal.create_inputs(b))
                });
                if need_sync {
                    sync_indexed_inputs(window, cx, &wid, |s| {
                        (
                            &mut s.seal.pending_sync_inputs,
                            s.seal.inputs.as_ref(),
                            &s.seal.drafts,
                        )
                    });
                }
                if need_load {
                    update_window_state(cx, &wid, |s| s.seal.disk_load_started = true);
                    this.run_seal_job(J::LoadDisk { manual: false }, None, cx);
                }
            });
        });
        let fstrip = |rows: &mut Vec<AnyElement>, items: &[(&'static str, f32, usize)]| {
            if let Some(ins) = &sl.inputs {
                rows.push(indexed_strip(ins, items, []));
            }
        };
        let amt_for = |dec| {
            parse_positive_decimal_units(&sl.drafts[S_AMT], dec)
                .ok()
                .map(|u| u.to_dec_string())
        };
        let fresh_q = |k, pid: &str, dst, amt: &Option<String>, r: Option<&str>| {
            if let Some(pq) = pv.as_ref().and_then(|p| p.quote.as_ref()) {
                return (pq.kind == k && pq.position_id.eq_ignore_ascii_case(pid)).then_some(pq);
            }
            amt.as_deref()
                .and_then(|a| sl.quote.as_ref().filter(|q| q.is_fresh(k, pid, dst, a, r)))
        };
        let bkp_m = match backup_gate {
            SealBackupGate::VerifiedByBinary { .. } => "Verified (0600)",
            SealBackupGate::ExportedUnverified { .. } => "Export Fresh Backup",
            SealBackupGate::NotExported => "Not Exported",
        };
        let metrics = vec![
            MetricItem::new("Network", format!("Sepolia ({SEPOLIA_CHAIN_ID})"))
                .subtitle(pick(SEAL_MAINNET_AUDITED, "Audited", "Mainnet locked off"))
                .primary(),
            MetricItem::new(
                "Prover RAM",
                Format::bytes(reg.prover_memory.available_headroom_bytes),
            )
            .subtitle(pick(suf, "Need >= 750 MiB", "Pause local AI")),
            MetricItem::new("Backup Gate", bkp_m).subtitle("0600 archive"),
        ];

        let mut rows: Vec<AnyElement> = vec![runtime_row];
        if let Some((_, lbl)) = sl.active_job {
            let cb = Btn::of(
                "seal-cancel-worker",
                "Cancel Worker",
                Btn::Ghost,
                false,
                cx.listener(|t, _, _, cx| {
                    cancel_work_dir(&t.service.data_dir(), false);
                    t.pf_update(cx, |s| {
                        s.seal.cancel_in_flight();
                        s.set_status("Stopped active SEAL worker.");
                    });
                }),
            );
            rows.push(Row::sub("Active SEAL Worker", lbl, cb, cx));
        }

        match sl.tab {
            SealTab::Overview => {
                let setup_incomplete = !has_bin || !has_signer;
                let synced = balances.is_some();
                let seal_steps = [
                    ("1. Verified Binary", if has_bin { 2u8 } else { 1 }),
                    (
                        "2. Sepolia Signer",
                        if has_signer {
                            2
                        } else if has_bin {
                            1
                        } else {
                            0
                        },
                    ),
                    (
                        "3. Synced",
                        if synced {
                            2
                        } else if !setup_incomplete {
                            1
                        } else {
                            0
                        },
                    ),
                ];
                rows.push(
                    UiSurface::padded(UiSurface::step_progress(
                        "seal-setup-steps",
                        &seal_steps,
                        cx,
                    ))
                    .into_any_element(),
                );
                rows.extend(pack_row);
                let bin_sub = match resolved_bin {
                    Some((v, src)) => format!(
                        "{} · sha256:{} · {}",
                        src.label(),
                        cloak_ui_kit::Format::end_truncate(&v.sha256_hex, 13),
                        mid(&v.executable_path, 48)
                    ),
                    None => binary_note.cloned().unwrap_or_else(|| {
                        "Install the anon_funds_seal pack above (recommended), or compute a \
                         local binary digest (`shasum -a 256 /path/to/seal`), paste the 64-hex \
                         SHA-256 below, and pick the binary."
                            .into()
                    }),
                };
                let pin_ok = strip_sha(&sl.drafts[S_PIN]).len() == 64;
                let rescan_lbl = pick(busy, "Checking…", "Rescan");
                let bin_title = pick(
                    setup_incomplete,
                    "Step 1 · Verified SEAL Worker Binary",
                    "Verified SEAL Worker Binary",
                );
                rows.push(Row::selectable(
                    "seal-binary-row",
                    bin_title,
                    bin_sub,
                    has_bin,
                    Btn::pair(
                        act(
                            "seal-rescan-disk",
                            rescan_lbl,
                            locked || busy,
                            J::LoadDisk { manual: true },
                        ),
                        act(
                            "seal-pick-bin",
                            "Pick & Pin Local Binary…",
                            locked || busy || !live_ok || !pin_ok,
                            J::PickAndPinBinary(sl.drafts[S_PIN].clone()),
                        ),
                    ),
                    cx,
                ));
                if !has_bin {
                    fstrip(&mut rows, &[("seal-pin-sha", 260., S_PIN)]);
                }
                rows.push(Row::kv_sub(
                    "OS Process Confinement",
                    confinement_summary(),
                    "Loopback RPC",
                    cx,
                ));
                let sg_sub = match signer {
                    Some(sg) if sg.configured => format!(
                        "{} · {} (fund with Sepolia ETH for gas/deposits)",
                        mask_if_shielded(sg.address.as_deref().unwrap_or("—"), h),
                        sg.backing.label
                    ),
                    _ => "Dedicated Sepolia secp256k1 signer sealed in Cloak SecretStore.".into(),
                };
                let sg_btn = if has_signer {
                    let a = signer.and_then(|s| s.address.clone()).unwrap_or_default();
                    self.seal_copy("seal-copy-signer", "Copy Signer", a, locked || preview, cx)
                } else {
                    pri(
                        "seal-provision-signer",
                        "Create Sepolia Signer",
                        locked || busy || !live_ok,
                        J::ProvisionSigner,
                    )
                };
                let sg_title = pick(
                    setup_incomplete,
                    "Step 2 · Sepolia Signer Custody",
                    "Sepolia Signer Custody",
                );
                rows.push(Row::selectable(
                    "seal-signer-row",
                    sg_title,
                    sg_sub,
                    has_signer,
                    sg_btn,
                    cx,
                ));
                rows.push(readout_row(
                    "seal-contracts",
                    format!(
                        "Pinned Sepolia Deployment ({} · {})",
                        cloak_ui_kit::Format::plural(
                            reg.pinned_code_hash_count,
                            "code hash",
                            "code hashes"
                        ),
                        cloak_ui_kit::Format::plural(positions.len(), "position", "positions"),
                    ),
                    format!("Pool {SEPOLIA_POOL}\nRFQ {SEPOLIA_RFQ_ADAPTER}"),
                    "Zero ASPs",
                    cx,
                ));
                let sync_sub = balances.map_or_else(
                    || "Sync Sepolia balances, notes, and pending payments over Tor.".into(),
                    |b| {
                        let blk = b
                            .block
                            .trim()
                            .parse::<u64>()
                            .map_or_else(|_| b.block.clone(), cloak_ui_kit::Format::thousands);
                        format!(
                            "Block {blk} · {} ({} reserved) · {}",
                            cloak_ui_kit::Format::plural(b.note_count, "note", "notes"),
                            cloak_ui_kit::Format::thousands(b.reserved_note_count as u64),
                            cloak_ui_kit::Format::plural(b.payments.len(), "payment", "payments"),
                        )
                    },
                );
                rows.push(Row::sub(
                    "Shielded Wallet Sync",
                    sync_sub,
                    pri(
                        "seal-sync",
                        "Sync Balances via Tor",
                        !ready_net,
                        J::Exec(SealAction::Balance),
                    ),
                    cx,
                ));
                rows.extend(own_qr_row);
                if let Some(snap) = balances {
                    for (label, list) in [
                        ("Private Cash", &snap.idle_balances),
                        ("Private Aave Earn", &snap.aave_earn_balances),
                    ] {
                        for (ix, r) in list
                            .iter()
                            .enumerate()
                            .filter(|(_, r)| r.shares != "0" || r.assets != "0")
                        {
                            let amt = mask_if_shielded(
                                &format!("{} {}", fmt_atomic(&r.assets, r.decimals), r.symbol),
                                h,
                            );
                            let sh = format!(
                                "Shares: {}",
                                mask_if_shielded(&fmt_atomic(&r.shares, r.decimals), h)
                            );
                            rows.push(readout_row(
                                format!("seal-bal-{label}-{ix}"),
                                format!("{} · {label}", r.symbol),
                                sh,
                                amt,
                                cx,
                            ));
                        }
                    }
                    for (ix, pm) in snap.payments.iter().take(8).enumerate() {
                        let is_in = is_incoming_payment(&pm.direction);
                        rows.push(Row::sub(
                            format!(
                                "Pending Payment · {} ({})",
                                Format::humanize_enum(&pm.direction),
                                Format::humanize_enum(&pm.status)
                            ),
                            format!(
                                "{} · shares {}",
                                mid(&pm.commitment, 22),
                                mask_if_shielded(&pm.shares, h)
                            ),
                            act(
                                &format!("seal-pm-act-{ix}"),
                                pick(is_in, "Claim", "Reclaim (7d+)"),
                                !ready_net || !suf,
                                J::Exec(if is_in {
                                    SealAction::PaymentClaim {
                                        commitment: pm.commitment.clone(),
                                        execute: true,
                                    }
                                } else {
                                    SealAction::PaymentReclaim {
                                        commitment: pm.commitment.clone(),
                                        execute: true,
                                    }
                                }),
                            ),
                            cx,
                        ));
                    }
                }
            }
            SealTab::DepositEarn => {
                let p_opts = positions
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (i, pos_label(p)))
                    .collect();
                rows.push(Row::sub(
                    format!(
                        "Active Position ({} · {} decimals)",
                        pos_label(pos),
                        pos.decimals
                    ),
                    format!("Token {}", mid(&pos.token, 26)),
                    self.seal_idx_bar(
                        "seal-pos",
                        p_opts,
                        sl.selected_pos_idx,
                        |sl, i| sl.selected_pos_idx = i,
                        cx,
                    ),
                    cx,
                ));
                fstrip(
                    &mut rows,
                    &[
                        ("seal-de-amt", 160., S_AMT),
                        ("seal-de-recip", 220., S_RECIP),
                    ],
                );
                let amt = amt_for(pos.decimals);
                let amt_s = amt.clone().unwrap_or_default();
                let dep_q = fresh_q(SealQuoteKind::Deposit, &pos.id, None, &amt, None);
                rows.push(self.seal_quote(
                    (
                        format!("1. Public Deposit → {}", pos_label(pos)),
                        "Deposits are public on Sepolia. Quote minShares before executing.",
                    ),
                    dep_q,
                    (
                        (
                            "seal-quote-dep",
                            "Quote Deposit",
                            !ready_net || amt.is_none(),
                        ),
                        (
                            "seal-exec-dep",
                            "Execute Deposit",
                            !ready_net || dep_q.is_none() || !suf,
                        ),
                    ),
                    |m| A::Deposit {
                        position: pos.id.clone(),
                        amount_atomic: amt_s.clone(),
                        execute: m.is_some(),
                        min_shares: m,
                    },
                    cx,
                ));
                let pairs = find_convertible_position_pairs(positions);
                if let Some(&(si, di)) =
                    pairs.get(sl.convert_pair_idx.min(pairs.len().saturating_sub(1)))
                {
                    let (src_p, dst_p) = (&positions[si], &positions[di]);
                    let copts = pairs
                        .iter()
                        .enumerate()
                        .map(|(pi, &(s, d))| {
                            let dm = pick(positions[d].mode == "aave", "Aave", "Cash");
                            (pi, format!("{} → {dm}", pos_label(&positions[s])))
                        })
                        .collect();
                    rows.push(Row::sub(
                        "2. Private Cash ↔ Aave Earn (Convertible Assets Only)",
                        "WETH & WBTC have idle mode only and are excluded.",
                        self.seal_idx_bar(
                            "seal-conv-pair",
                            copts,
                            sl.convert_pair_idx,
                            |sl, i| sl.convert_pair_idx = i,
                            cx,
                        ),
                        cx,
                    ));
                    let c_amt = amt_for(src_p.decimals);
                    let c_s = c_amt.clone().unwrap_or_default();
                    let c_q = fresh_q(
                        SealQuoteKind::Convert,
                        &src_p.id,
                        Some(&dst_p.id),
                        &c_amt,
                        None,
                    );
                    rows.push(self.seal_quote(
                        (
                            format!("Convert {} → {}", pos_label(src_p), pos_label(dst_p)),
                            "Quote destination shares before proving conversion.",
                        ),
                        c_q,
                        (
                            (
                                "seal-quote-conv",
                                "Quote Convert",
                                !ready_net || c_amt.is_none(),
                            ),
                            (
                                "seal-exec-conv",
                                "Execute Convert",
                                !ready_net || c_q.is_none() || !suf,
                            ),
                        ),
                        |m| A::Convert {
                            source: src_p.id.clone(),
                            destination: dst_p.id.clone(),
                            shares: c_s.clone(),
                            execute: m.is_some(),
                            min_shares: m,
                        },
                        cx,
                    ));
                }
                let wd_r = if sl.drafts[S_RECIP].trim().is_empty() {
                    Ok(None)
                } else {
                    parse_nonzero_evm_addr(&sl.drafts[S_RECIP]).map(Some)
                };
                let wd_low = wd_r
                    .as_ref()
                    .ok()
                    .and_then(|o| o.as_ref().map(|r| r.to_ascii_lowercase()));
                let wd_q = fresh_q(
                    SealQuoteKind::Withdraw,
                    &pos.id,
                    None,
                    &amt,
                    wd_low.as_deref(),
                );
                let wd_rec = wd_r.as_ref().ok().cloned().flatten();
                rows.push(self.seal_quote(
                    (
                        format!("3. Public Withdraw from {}", pos_label(pos)),
                        "Leave recipient blank to withdraw to your Sepolia signer, or enter a 0x address.",
                    ),
                    wd_q,
                    (
                        ("seal-quote-wd", "Quote Withdraw", !ready_net || amt.is_none() || wd_r.is_err()),
                        ("seal-exec-wd", "Execute Withdraw", !ready_net || wd_q.is_none() || !suf),
                    ),
                    |m| A::Withdraw {
                        position: pos.id.clone(),
                        shares: amt_s.clone(),
                        recipient_evm: wd_rec.clone(),
                        execute: m.is_some(),
                        min_assets: m,
                    },
                    cx,
                ));
                let cons_sub = dry_run.cloned().unwrap_or_else(|| {
                    "Merges up to 8 smaller notes into one spendable note.".into()
                });
                let cons = |ex| {
                    J::Exec(SealAction::Consolidate {
                        position: pos.id.clone(),
                        execute: ex,
                    })
                };
                rows.push(self.seal_pair(
                    format!("4. Consolidate Notes ({})", pos_label(pos)),
                    cons_sub,
                    (
                        "seal-plan-cons",
                        "Plan Consolidate",
                        !ready_net,
                        cons(false),
                    ),
                    (
                        "seal-exec-cons",
                        "Consolidate",
                        !ready_net || !suf,
                        cons(true),
                    ),
                    cx,
                ));
            }
            SealTab::SendSwap => {
                fstrip(
                    &mut rows,
                    &[
                        ("seal-send-amt", 160., S_AMT),
                        ("seal-send-recip", 260., S_RECIP),
                    ],
                );
                let val_sub =
                    format_recipient_validation(sl.recipient_validation.as_ref(), &pos_label(pos));
                if let Some(m_bar) = send_mode_bar {
                    rows.push(Row::sub("Payment Mode & Address Check", val_sub, m_bar, cx));
                }
                let s_amt = amt_for(pos.decimals);
                let bad = !ready_net
                    || s_amt.is_none()
                    || !matches!(sl.recipient_validation, Some(Ok(_)));
                let (sh, rec) = (
                    s_amt.unwrap_or_default(),
                    sl.drafts[S_RECIP].trim().to_owned(),
                );
                let send_sub = dry_run.cloned().unwrap_or_else(|| {
                    "Dry-run checks notes without broadcasting; Execute requires owner confirmation.".into()
                });
                let send_j = |ex| {
                    J::Exec(SealAction::PaymentSend {
                        position: pos.id.clone(),
                        shares: sh.clone(),
                        recipient_seal: rec.clone(),
                        output_path: String::new(),
                        direct_final: sl.send_direct_final,
                        execute: ex,
                    })
                };
                rows.push(self.seal_pair(
                    format!("Private Send ({})", pos_label(pos)),
                    send_sub,
                    ("seal-plan-send", "Dry-Run Plan", bad, send_j(false)),
                    (
                        "seal-exec-send",
                        "Send Privately",
                        bad || !suf,
                        send_j(true),
                    ),
                    cx,
                ));
                if let Some(pf) = payment_file {
                    rows.push(readout_row(
                        "seal-last-payment-file",
                        "Last Exported Payment File",
                        pf.clone(),
                        "0600 JSON",
                        cx,
                    ));
                }
                rows.push(Row::sub(
                    "Import Incoming Payment File",
                    "Import a peer payment JSON file so it appears in your claimable payments list.",
                    act(
                        "seal-import-payment",
                        "Import Payment File…",
                        !ready_net,
                        J::Exec(SealAction::PaymentImport {
                            input_path: String::new(),
                        }),
                    ),
                    cx,
                ));
                let rfq_sub = rfq_pre.cloned().unwrap_or_else(|| {
                    "Generates a real receiving precommitment for hosted RFQ makers. Live hosted \
                     quote discovery is not exposed in seal-cli yet; makers see requested \
                     positions, amounts, and accepted taker legs."
                        .into()
                });
                let mut r_bar = UiSurface::bar().child(act(
                    "seal-rfq-pre",
                    &format!("Generate RFQ Precommitment ({})", pos.symbol),
                    !ready_net,
                    J::Exec(SealAction::RfqPrecommitment {
                        position: pos.id.clone(),
                    }),
                ));
                if let Some(pre) = rfq_pre.cloned() {
                    r_bar = r_bar.child(self.seal_copy(
                        "seal-copy-rfq",
                        "Copy",
                        pre,
                        locked || preview,
                        cx,
                    ));
                }
                rows.push(Row::selectable(
                    "seal-rfq-row",
                    "Private Swap / RFQ Receiving Precommitment",
                    rfq_sub,
                    rfq_pre.is_some(),
                    r_bar,
                    cx,
                ));
            }
            SealTab::Backup => {
                let bkp = disk.backups_by_deployment.get(&reg.pins.deployment_id);
                let b_sub = match bkp {
                    Some(b) if b.stale_reason.is_some() => format!(
                        "{} (last: {})",
                        b.stale_reason.as_deref().unwrap_or_default(),
                        mid(&b.path, 42)
                    ),
                    Some(b) => format!(
                        "Verified 0600 archive {} · sha256:{}",
                        mid(&b.path, 42),
                        cloak_ui_kit::Format::end_truncate(&b.sha256_hex, 13)
                    ),
                    None => BACKUP_WARNING.into(),
                };
                let b_btns = UiSurface::bar()
                    .child(pri(
                        "seal-export-backup",
                        "Export 0600 Backup…",
                        !ready_off,
                        J::Exec(SealAction::AccountExport {
                            output_path: String::new(),
                        }),
                    ))
                    .child(act(
                        "seal-verify-backup",
                        "Verify Backup…",
                        locked || busy || !live_ok || !has_bin,
                        J::VerifyBackupFile,
                    ))
                    .child(act(
                        "seal-import-backup",
                        "Import Backup…",
                        !ready_net,
                        J::Exec(SealAction::AccountImportBackup {
                            input_path: String::new(),
                        }),
                    ));
                rows.push(Row::selectable(
                    "seal-backup-ops",
                    "Encrypted 0600 Backup (Export & Verify Work Offline)",
                    b_sub,
                    bkp.is_some(),
                    b_btns,
                    cx,
                ));
                if let Some(words) = sl.one_time_recovery_words.clone() {
                    let wipe = Btn::of(
                        "seal-wipe-words",
                        "Wipe From Screen",
                        Btn::Primary,
                        false,
                        cx.listener(|t, _, _, cx| {
                            t.pf_update(cx, |s| {
                                wipe_opt_secret(&mut s.seal.one_time_recovery_words)
                            });
                        }),
                    );
                    rows.push(Row::selectable(
                        "seal-one-time-words",
                        "One-Time 24 Recovery Words (Save Now — Never Stored Plaintext)",
                        mask_if_shielded(&words, h),
                        true,
                        Btn::pair(
                            self.seal_copy(
                                "seal-copy-words",
                                "Copy (30s Scrub)",
                                words,
                                locked,
                                cx,
                            ),
                            wipe,
                        ),
                        cx,
                    ));
                }
                fstrip(&mut rows, &[("seal-words-in", 280., S_WORDS)]);
                let wc = count_recovery_words(&sl.drafts[S_WORDS]);
                rows.push(self.seal_pair(
                    "Create or Restore 24-Word SEAL Account",
                    format!("24 words rebuild on-chain notes; encrypted backup restores memos & RFQ legs ({wc}/24 words entered)."),
                    (
                        "seal-account-new",
                        "Create New Account",
                        !ready_net,
                        J::Exec(SealAction::AccountNew {
                            words_out: String::new(),
                        }),
                    ),
                    (
                        "seal-import-words",
                        "Restore 24 Words",
                        !ready_net || wc != 24,
                        J::ImportWords(sl.drafts[S_WORDS].clone()),
                    ),
                    cx,
                ));
            }
        }

        let title = pick(
            SEAL_MAINNET_AUDITED,
            "SEAL Audited Build",
            "Sepolia Testnet Preview — Mainnet Compile-Locked Off",
        );
        FormPageBuilder::new("seal-panel")
            .gap(12.)
            .standalone(packs_hook, cx)
            .standalone(mount, cx)
            .standalone(tabs, cx)
            .banner(
                NoticeTone::SecurityOrange,
                title,
                Some(SECURITY_DISCLOSURE.into()),
                cx,
            )
            .metrics(metrics, cx)
            .bare_section("seal-core-group", cx)
            .rows(rows)
            .finish(cx)
    }
}
