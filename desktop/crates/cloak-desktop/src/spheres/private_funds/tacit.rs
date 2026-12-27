mod prover;
mod wallet;

use super::break_ui::tacit_preview;
use super::rail_panels::RailPanel;
use super::rail_panels::{funds_session_open, map_pack_tone};
use super::*;
use cloak_core::starfish;
use cloak_core::starfish_journal::{StarfishJournalView, StarfishOpRecord};
use cloak_core::starfish_live::{StarfishLiveSnapshot as Snapshot, *};
use cloak_core::tacit_pay;
use cloak_desktop_service::domains::wallet_review::read_starfish_archive_file;
use cloak_pack_private_crypto::normalize_tor_endpoint as normalize_tor_proxy;
use cloak_pack_private_crypto::tacit::{
    active_verifiers_label, bookmark_source, destination_total, format_pq_coverage_summary,
    journal_summary_line, op_phase_label, recovery_advisory as pack_recovery_advisory,
    vanity_is_better,
};
use cloak_ui_kit::{Btn, FormPageBuilder, Format, MetricItem, Row, UiSurface};
use std::sync::Arc;

fn read_archive(path: &Path) -> anyhow::Result<String> {
    read_starfish_archive_file(path).map_err(anyhow::Error::msg)
}

fn recovery_advisory(snap: Option<&Snapshot>) -> (NoticeTone, String, String) {
    let (tone, title, body) = pack_recovery_advisory(snap);
    (map_pack_tone(tone), title, body)
}

type Request = Option<(u64, Arc<str>)>;

#[derive(Default, Clone)]
pub(super) struct TacitUiState {
    prover: prover::Prover,
    wallet: wallet::WalletPanel,
    pub(super) pay_address: String,
    pub(super) pay_eth: String,
    pay_summary: Option<String>,
    prover_binary_verified: bool,
    pq_report: Option<PqCoverageReport>,
    live_req: Request,
    history_req: Request,
    history_digest: Option<String>,
    pq_req: Request,
    vault_req: Request,
    journal_requested: bool,
    journal_view: Option<Arc<StarfishJournalView>>,
    archive_summary: String,
    contracts_expanded: bool,
    vanity_best: Option<VanityBatchResult>,
    vanity_iterations: u64,
}

#[derive(Clone)]
enum Job {
    Live,
    History,
    Pq,
    Load,
    Reconcile,
    Import,
    Wallet,
    Remove(String),
}

impl TacitUiState {
    pub(super) fn amount_edited(&mut self) {
        self.wallet.discard_review();
    }

    pub(super) fn clear_wallet(&mut self) {
        self.wallet.reset();
    }

    pub(super) fn edit_pay_address(&mut self, value: String) {
        self.pay_address = value;
        self.refresh_pay();
    }

    pub(super) fn edit_pay_eth(&mut self, value: String) {
        self.pay_eth = value;
        self.refresh_pay();
    }

    fn refresh_pay(&mut self) {
        let address = self.pay_address.as_str();
        if address.is_empty() {
            self.pay_summary = None;
            return;
        }
        let summary = if self.pay_eth.is_empty() {
            match tacit_pay::check_address(address) {
                Ok(_) => "Pool address format checked. Enter ETH to compare a draft.".into(),
                Err(message) => message.to_owned(),
            }
        } else {
            match tacit_pay::review(address, &self.pay_eth, 1) {
                Ok(r) => format!(
                    "{} ETH · {} wei\nComparison code  {}\n{}",
                    r.amount_eth,
                    r.amount_wei,
                    r.review_code,
                    r.notice()
                ),
                Err(message) => message.to_owned(),
            }
        };
        self.pay_summary = Some(summary);
    }

    fn clear_pay(&mut self) {
        self.pay_address.clear();
        self.pay_eth.clear();
        self.pay_summary = None;
    }

    pub(super) fn cancel_network_only(&mut self) {
        self.wallet.cancel_scan();
        for (_, id) in [
            self.live_req.take(),
            self.pq_req.take(),
            self.history_req.take(),
        ]
        .into_iter()
        .flatten()
        {
            cancel_live_request(&id);
        }
    }

    pub(super) fn cancel_in_flight(&mut self) {
        self.prover.cancel();
        self.wallet.reset();
        self.cancel_network_only();
        self.vault_req = None;
        self.journal_requested = false;
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        if hard {
            *self = Self::default();
        }
    }

    fn apply_journal_view(&mut self, view: Arc<StarfishJournalView>, reconciled: Option<usize>) {
        self.archive_summary = journal_summary_line(&view, reconciled);
        self.journal_view = Some(view);
    }
}

fn mine(s: &mut PrivateFundsUiState) {
    let t = &mut s.tacit;
    let req = VanityMineRequest {
        scheme: VanityScheme::TacitCreate3,
        deployer: None,
        factory: None,
        init_code_hash: None,
        chain_id: 1,
        start_nonce: t.vanity_iterations,
        iterations: 512,
    };
    let res = match mine_vanity_batch(&req) {
        Ok(res) => res,
        Err(e) => return s.set_error(e),
    };
    t.vanity_iterations = res.next_nonce;
    if vanity_is_better(&res, t.vanity_best.as_ref()) {
        t.vanity_best = Some(res);
    }
    s.error_banner = None;
}

enum Reply {
    History(String),
    Wallet(Arc<cloak_core::starfish_view::WalletView>),
    Coverage(PqCoverageReport),
    Journal(Arc<StarfishJournalView>, Option<usize>),
}

fn tacit_btn(
    id: impl Into<ElementId>,
    label: &'static str,
    style: Btn,
    dis: bool,
    job: Job,
    cx: &Context<WorkspaceWindow>,
) -> gpui_kit::component::button::Button {
    Btn::of(
        id,
        label,
        style,
        dis,
        cx.listener(move |t, _, _, cx| t.run_tacit(job.clone(), cx)),
    )
}

impl WorkspaceWindow {
    fn run_tacit(&self, job: Job, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) {
            return;
        }
        let (net, slot): (bool, fn(&mut TacitUiState) -> &mut Request) = match job {
            Job::Live => (true, |t| &mut t.live_req),
            Job::History => (true, |t| &mut t.history_req),
            Job::Pq => (true, |t| &mut t.pq_req),
            _ => (false, |t| &mut t.vault_req),
        };
        cx.notify();
        let s = cx
            .default_global::<state::PrivateFundsUiRegistry>()
            .0
            .entry_mut(&self.window_id);
        if net && let Some((_, old)) = slot(&mut s.tacit).take() {
            return cancel_live_request(&old);
        }
        if matches!(job, Job::History) {
            s.tacit.history_digest = None;
        }
        if matches!(job, Job::Load) {
            s.tacit.journal_requested = true;
        }
        let Ok(snap0) = self.service.snapshot() else {
            return s.set_error("Cloak is reconnecting. Try again.");
        };
        let (sgen, epoch) = (snap0.service_generation, snap0.policy_epoch);
        if snap0.locked
            || !snap0.private_unlocked
            || (net && (!funds_session_open(&snap0) || !snap0.tor_available))
        {
            return s.set_error(Format::pick(
                net,
                "Unlock Money and connect Tor first.",
                "Unlock Money first.",
            ));
        }
        let addr = s.recipient_draft.trim().to_owned();
        if let (Job::Pq, Err(e)) = (&job, parse_address_strict(&addr, false)) {
            return s.set_error(e);
        }
        let (ui_gen, seq) = (s.ui_generation, s.next_async_seq());
        let id = uuid::Uuid::new_v4().to_string();
        let token = Arc::<str>::from(id.as_str());
        let active = Arc::downgrade(&token);
        *slot(&mut s.tacit) = Some((seq, token));
        let svc = self.service.clone();
        let current = move |svc: &DesktopService| {
            svc.snapshot().ok().filter(|s| {
                !s.locked
                    && s.private_unlocked
                    && (s.service_generation, s.policy_epoch) == (sgen, epoch)
                    && (!net || (funds_session_open(s) && s.tor_available))
            })
        };
        let refresh_rails = matches!(job, Job::Import | Job::Reconcile | Job::Remove(_));
        let picker = matches!(job, Job::Import | Job::Wallet).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Open Starfish JSON".into()),
            })
        });
        let save = matches!(job, Job::History)
            .then(|| cx.prompt_for_new_path(&svc.data_dir(), Some("starfish-history.json")));
        let work = async move {
            let valid = || current(&svc).filter(|_| active.strong_count() > 0);
            let live = valid().ok_or("Session changed.")?;
            let reply = match job {
                Job::History => {
                    let Ok(Ok(Some(path))) = save.ok_or("Cannot open file picker.")?.await else {
                        return Ok(None);
                    };
                    valid().ok_or("Session changed.")?;
                    let endpoint = svc.probe_private_funds_tor_readiness().0;
                    let tor = endpoint.as_deref().map(normalize_tor_proxy);
                    let (bytes, digest) = svc
                        .runtime_bridge()
                        .block_on(history::fetch(
                            live.security_profile,
                            live.offline_session_enforced,
                            tor,
                            &id,
                        ))
                        .map_err(|e| e.message)?;
                    valid().ok_or("Session changed.")?;
                    wallet::save_history(&path, &bytes, || valid().is_some()).map_err(
                        |_| "History not saved. Check the session and choose a new file.",
                    )?;
                    Reply::History(digest)
                }
                Job::Import | Job::Wallet => {
                    let picked = picker.ok_or("Cannot open file picker.")?.await;
                    let Some(paths) = picked.unwrap_or(Ok(None)).map_err(|e| e.to_string())? else {
                        return Ok(None);
                    };
                    let path = paths.first().ok_or("Select an archive.")?;
                    valid().ok_or("Session changed.")?;
                    let raw = read_archive(path).map_err(|e| e.to_string())?;
                    if matches!(job, Job::Wallet) {
                        Reply::Wallet(cloak_core::starfish_view::read_view(&raw)?.into())
                    } else {
                        Reply::Journal(
                            svc.tacit_ingest_archive(&raw)
                                .map_err(|e| e.message)?
                                .2
                                .into(),
                            None,
                        )
                    }
                }
                Job::Load => Reply::Journal(
                    svc.tacit_journal_view().map_err(|e| e.message)?.into(),
                    None,
                ),
                Job::Reconcile => {
                    let (v, n) = svc.tacit_reconcile_journal().map_err(|e| e.message)?;
                    Reply::Journal(v.into(), Some(n))
                }
                Job::Remove(k) => Reply::Journal(
                    svc.tacit_remove_note(&k).map_err(|e| e.message)?.into(),
                    None,
                ),
                Job::Live | Job::Pq => {
                    let ep = svc.probe_private_funds_tor_readiness().0;
                    let tor = ep.as_deref().map(normalize_tor_proxy);
                    let pq = matches!(job, Job::Pq).then_some(addr.as_str());
                    match svc.tacit_fetch_live_network(
                        live.security_profile,
                        live.offline_session_enforced,
                        tor,
                        pq,
                        &id,
                    )? {
                        Ok(cov) => Reply::Coverage(cov),
                        Err(snap) => {
                            valid().ok_or("Request cancelled.")?;
                            let v = svc
                                .tacit_record_live_snapshot(snap)
                                .map_err(|e| e.message)?;
                            Reply::Journal(v.into(), None)
                        }
                    }
                }
            };
            Ok::<_, String>(Some(reply))
        };
        cx.spawn(async move |weak, cx| {
            let result = cx.background_executor().spawn(work).await;
            let _ = weak.update(cx, |this, cx| {
                let mut updated = false;
                this.pf_update(cx, |s| {
                    let t = &mut s.tacit;
                    if slot(t).take_if(|(q, _)| *q == seq).is_none()
                        || s.ui_generation != ui_gen
                        || current(&this.service).is_none()
                    {
                        return;
                    }
                    match result {
                        Ok(Some(Reply::History(digest))) => t.history_digest = Some(digest),
                        Ok(Some(Reply::Wallet(view))) => {
                            if !s.privacy_shield_hidden {
                                t.wallet.reset();
                                t.wallet.view = Some(view);
                            }
                        }
                        Ok(Some(Reply::Coverage(r))) => t.pq_report = Some(r),
                        Ok(Some(Reply::Journal(view, n))) => {
                            t.apply_journal_view(view, n);
                            updated = true;
                        }
                        Ok(None) => return,
                        Err(e) => return s.set_error(e),
                    }
                    s.error_banner = None;
                });
                if updated && refresh_rails && !this.is_any_break_ui_active(cx) {
                    this.refresh_private_rails_runtime_status(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn tacit_refresh_journal(&self, cx: &mut Context<Self>) {
        if self.is_any_break_ui_active(cx) || self.session.read(cx).private_locked() {
            return;
        }
        let load = with_window_state(cx, &self.window_id, |s| {
            s.active_rail == PrivateFundsRailId::Tacit
                && s.tacit.live_req.is_none()
                && s.tacit.vault_req.is_none()
        });
        if load {
            self.run_tacit(Job::Load, cx);
        }
    }

    pub(super) fn panel_tacit_view(
        &self,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, sess) = (panel.state, panel.session);
        let mode = self.break_ui_mode(cx);
        let preview = mode != BreakUiMode::Normal;
        let pv = tacit_preview(mode, st.recipient_draft.trim());
        let (t, locked) = (&st.tacit, sess.private_locked());
        let blocked = !panel.policy.network_allowed || !sess.tor_available || preview;
        if !locked && !t.journal_requested && !preview {
            super::shell::defer_pf(cx, |w, cx| {
                let load = with_window_state(cx, &w.window_id, |s| {
                    s.active_rail == PrivateFundsRailId::Tacit
                        && s.tacit.live_req.is_none()
                        && s.tacit.vault_req.is_none()
                        && !s.tacit.journal_requested
                });
                if load {
                    w.run_tacit(Job::Load, cx);
                }
            });
        }
        let view = pv
            .as_ref()
            .map_or(t.journal_view.as_deref(), |p| p.journal_view.as_deref());
        let archive_summary = pv
            .as_ref()
            .map_or(t.archive_summary.as_str(), |p| p.archive_summary.as_str());
        let pq_report = pv
            .as_ref()
            .map_or(t.pq_report.as_ref(), |p| p.pq_report.as_ref());
        let vanity_best = pv
            .as_ref()
            .map_or(t.vanity_best.as_ref(), |p| p.vanity_best.as_ref());
        let vanity_iters = pv
            .as_ref()
            .map_or(t.vanity_iterations, |p| p.vanity_iterations);
        let prover_verified = pv
            .as_ref()
            .map_or(t.prover_binary_verified, |p| p.prover_binary_verified);
        let snap = view.and_then(|v| v.journal.last_live_snapshot.as_ref());
        let notes = view
            .into_iter()
            .flat_map(|v| v.journal.notes.iter().take(8).map(move |note| (note, v)));
        let ops: &[StarfishOpRecord] = view.map_or(&[], |v| v.journal.operations.as_slice());
        let mut rows = Vec::new();
        let mut metrics = Vec::new();
        let mut pools = Format::pick(
            blocked,
            "Import a public archive offline, or connect Tor for live balances.",
            "Check current pool balances and limits.",
        )
        .to_owned();
        if let Some(s) = snap {
            let active = active_verifiers_label(s.ziren_active, s.sp1_active);
            metrics = vec![
                MetricItem::new("Block Height", Format::thousands(s.height))
                    .subtitle("STARFISH")
                    .primary(),
                MetricItem::new("Pending Queue", Format::thousands(s.pending_queue))
                    .subtitle("Moves"),
                MetricItem::new("Verifiers", active).subtitle("Active"),
                MetricItem::new("Producer", Format::middle_truncate(&s.current_leader, 12))
                    .subtitle("Current turn"),
            ];
            let checked = if s.fetched_at_unix == 0 {
                "Not checked".to_owned()
            } else {
                chrono::DateTime::from_timestamp(s.fetched_at_unix as i64, 0)
                    .map(|dt| dt.format("%Y-%m-%d %H:%M UTC").to_string())
                    .unwrap_or_else(|| "Unknown".into())
            };
            pools = format!("Last checked {checked}");
            for p in &s.pools {
                pools += &format!(
                    "\n{} {}/{} · share {} · yield {}",
                    p.symbol,
                    p.pool_formatted,
                    p.cap_formatted,
                    p.share_price_formatted,
                    p.yield_formatted
                );
            }
        }
        let fetch = Format::pick(t.live_req.is_some(), "Cancel", "Check via Tor");
        let busy =
            locked || preview || t.vault_req.is_some() || t.live_req.is_some() || t.wallet.busy();
        let exporting = t.history_req.is_some();
        let (setup_rows, in_setup) = self.starfish_setup_rows(st, busy || exporting, blocked, cx);
        if !in_setup {
            rows.extend(self.starfish_tx_rows(st, busy || exporting, cx));
        }
        if !locked {
            const HINT: &str = "Compare a draft offline. Never paste links or recovery words.";
            let clear = self.state_button(
                "tacit-pay-clear",
                "Clear",
                t.pay_address.is_empty() && t.pay_eth.is_empty(),
                |s| {
                    s.tacit.clear_pay();
                    s.pending_input_sync = Some(PrivateFundsRailId::Tacit);
                },
                cx,
            );
            rows.push(Row::selectable(
                "tacit-pay-summary",
                "Pay review · Ethereum · No funds move",
                t.pay_summary.as_deref().unwrap_or(HINT).to_owned(),
                false,
                clear,
                cx,
            ));
            if let Some(inp) = &st.inputs {
                rows.push(Row::field_strip([
                    UiSurface::flex_input("tacit-pay-address", 260., &inp.tacit_address, false)
                        .into_any_element(),
                    UiSurface::flex_input("tacit-pay-eth", 140., &inp.tacit_eth, false)
                        .into_any_element(),
                ]));
            } else {
                rows.push(self.edit_inputs("tacit-pay-edit", "Enter Pay Details…", cx));
            }
        }
        rows.push(Row::sub(
            "Starfish pool status · Ethereum",
            pools,
            tacit_btn(
                "tacit-live",
                fetch,
                Btn::active_kind(!blocked && t.live_req.is_none()),
                t.live_req.is_none() && (blocked || busy),
                Job::Live,
                cx,
            ),
            cx,
        ));
        let history = t.history_digest.as_ref().map_or_else(
            || "Save public logs from two Ethereum providers via Tor for offline scanning.".into(),
            |digest| format!("Saved · Compare this SHA-256 in the offline worker\n{digest}"),
        );
        rows.push(Row::selectable(
            "starfish-history-digest",
            "Starfish history",
            history,
            true,
            tacit_btn(
                "starfish-history",
                Format::pick(exporting, "Cancel", "Save history…"),
                Btn::Ghost,
                !exporting && (blocked || busy),
                Job::History,
                cx,
            ),
            cx,
        ));
        let count = if view.is_some() {
            archive_summary
        } else if t.vault_req.is_some() {
            "Reading bookmarks…"
        } else {
            "Open bookmarks"
        };
        let mut detail =
            format!("{count} · Public totals do not prove ownership. Proofs are unchecked.");
        if t.contracts_expanded {
            for c in starfish::registry_snapshot().contracts {
                detail += &format!("\n{} · {}", c.label, c.address);
            }
        }
        let toggle = self.state_button(
            "tacit-contracts",
            Format::pick(t.contracts_expanded, "Hide Contracts", "Show Contracts"),
            false,
            |s| s.tacit.contracts_expanded ^= true,
            cx,
        );
        let actions = UiSurface::bar()
            .child(tacit_btn(
                "tacit-import",
                "Import Archive…",
                Btn::active_kind(blocked),
                busy,
                Job::Import,
                cx,
            ))
            .child(tacit_btn(
                "tacit-load",
                "Refresh",
                Btn::Ghost,
                busy,
                Job::Load,
                cx,
            ))
            .when(!ops.is_empty(), |b| {
                b.child(tacit_btn(
                    "tacit-reconcile",
                    "Reconcile",
                    Btn::Ghost,
                    busy,
                    Job::Reconcile,
                    cx,
                ))
            })
            .child(toggle);
        rows.push(Row::selectable(
            "tacit-pinned-contracts",
            "Public archives",
            detail,
            false,
            actions,
            cx,
        ));
        for (i, (note, journal)) in notes.enumerate() {
            let dest = Format::middle_truncate(&note.destination, 16);
            let rm = tacit_btn(
                format!("tacit-remove-{i}"),
                "Remove",
                Btn::Ghost,
                busy,
                Job::Remove(note.bookmark.clone()),
                cx,
            );
            rows.push(Row::sub(
                format!(
                    "{} · Block {} · Move {} · {dest}",
                    bookmark_source(note),
                    Format::thousands(note.block as u64),
                    note.position
                ),
                destination_total(note, journal),
                rm,
                cx,
            ));
        }
        for op in ops.iter().take(8) {
            let (dest, ph) = (
                Format::middle_truncate(&op.destination, 16),
                op_phase_label(op.phase),
            );
            let mut sub = format!(
                "{} {} → {dest} · epoch {}",
                op.amount_human, op.asset, op.approval_binding.policy_epoch
            );
            if op.needs_reconcile_on_reopen {
                sub += " · Interrupted — reconcile before retry";
            } else if let Some(ref err) = op.error_message {
                sub += &format!(" · {err}");
            }
            let kind_lbl = Format::humanize_enum(
                op.kind
                    .op_key()
                    .rsplit('.')
                    .next()
                    .unwrap_or(op.kind.op_key()),
            );
            rows.push(Row::kv_sub(format!("{kind_lbl} · {ph}"), sub, ph, cx));
        }
        let addr = st.recipient_draft.trim();
        let mut pq = "Check an Ethereum address on four chains via Tor.".to_owned();
        if let Some(r) = pq_report.filter(|r| preview || r.account.eq_ignore_ascii_case(addr)) {
            pq = format_pq_coverage_summary(r);
        }
        let pq_lbl = Format::pick(t.pq_req.is_some(), "Cancel", "Check via Tor");
        rows.push(Row::sub(
            "ERC-8810 PQ Backup",
            pq,
            tacit_btn(
                "tacit-pq",
                pq_lbl,
                Btn::Ghost,
                t.pq_req.is_none()
                    && (blocked || locked || parse_address_strict(addr, false).is_err()),
                Job::Pq,
                cx,
            ),
            cx,
        ));
        rows.push(Row::field_strip([match &st.inputs {
            Some(inp) => UiSurface::flex_input("tacit-address", 260., &inp.recipient, preview)
                .into_any_element(),
            None => self.edit_inputs("tacit-edit", "Enter Address…", cx),
        }]));
        let mut best = format!(
            "Factory {CREATEX_FACTORY} · {}",
            Format::plural(vanity_iters as usize, "salt", "salts")
        );
        if let Some(r) = vanity_best {
            best += &format!(
                "\n{} · {} · ~{} gas saved\nSalt {}",
                r.predicted_address,
                Format::plural(r.leading_zero_bits as usize, "zero bit", "zero bits"),
                Format::thousands(u64::from(r.calldata_gas_saved)),
                r.salt
            );
        }
        let mine_btn = self.state_button(
            "tacit-vanity-step",
            "Mine 512 Salts",
            locked || preview,
            mine,
            cx,
        );
        rows.push(Row::selectable(
            "tacit-vanity-best-readout",
            "CreateX Vanity Salt Miner",
            best,
            true,
            mine_btn,
            cx,
        ));
        rows.push(self.tacit_prover_row(st, busy, cx));
        const DIRS: &[&str] = &["tacit", "binaries", ""];
        let verify = self.verify_button(
            "tacit-verify-prover",
            ("Binary Verified", "Verify Local Binary"),
            (prover_verified, Btn::Ghost, locked || preview),
            |w| w.verify_sidecar("CLOAK_TACIT_PROVER_BIN", "tacit-prover", DIRS),
            |s, ok| s.tacit.prover_binary_verified = ok,
            cx,
        );
        rows.push(Row::sub(
            "Tacit V1 Prover",
            "Checks the local binary against Cloak’s manifest. The prover stays stopped.",
            verify,
            cx,
        ));
        rows.push(self.rail_runtime_status_row(st, cx));
        FormPageBuilder::new("tacit-panel")
            .gap(12.)
            .when(snap.is_some() || setup_rows.is_empty(), |p| {
                let (tone, title, body) = recovery_advisory(snap);
                p.banner(tone, title, Some(body.into()), cx)
            })
            .when(!metrics.is_empty(), |p| p.metrics(metrics, cx))
            .when(!setup_rows.is_empty(), |p| {
                p.section_sub(
                    "tacit-setup-group",
                    "Starfish Beta · Ethereum",
                    "For testing only. Open a public archive offline or check Ethereum via Tor.",
                    cx,
                )
                .rows(setup_rows)
            })
            .section("tacit-core-group", "Review, pool & history", cx)
            .rows(rows)
            .finish(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use cloak_core::agent_home::{PolicyDimensions, PolicyEpochStore};
    use cloak_core::starfish_journal::{
        STARFISH_MAX_NOTES, StageStarfishOpRequest, StarfishOpKind, build_journal_view,
        default_starfish_journal_path, ingest_verified_archive, reconcile_interrupted_operations,
        record_live_snapshot, remove_recovered_note, revalidate_operation_for_execution,
        stage_operation,
    };
    use cloak_core::trust_bundle::sha256_hex;
    use serde_json::json;
    use std::fs;
    use uuid::Uuid;

    #[core::prelude::v1::test]
    fn pay_review_replaces_stale_results_and_clears_on_disconnect() {
        let data: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../reference/fixtures/tacit-pay.v1.json"
        )))
        .unwrap();
        let mut t = TacitUiState::default();
        let address = data["unified"].as_str().unwrap();
        let code = data["codesAtPointZeroOneEth"][1].as_str().unwrap();
        t.edit_pay_address(address.to_owned());
        assert!(t.pay_summary.as_ref().unwrap().contains("format checked"));
        t.edit_pay_eth("0.01".into());
        assert!(t.pay_summary.as_ref().unwrap().contains(code));
        t.edit_pay_eth("0.0000000000000000001".into());
        assert!(!t.pay_summary.as_ref().unwrap().contains(code));
        t.edit_pay_eth("0.01".into());
        t.edit_pay_address(data["noPool"].as_str().unwrap().to_owned());
        assert!(t.pay_summary.as_ref().unwrap().contains("No Pay pool"));
        t.clear_pay();
        assert!(t.pay_address.is_empty() && t.pay_eth.is_empty() && t.pay_summary.is_none());
        t.edit_pay_address(address.to_owned());
        t.edit_pay_eth("0.01".into());
        t.teardown(true);
        assert!(t.pay_address.is_empty() && t.pay_eth.is_empty() && t.pay_summary.is_none());
    }

    fn archive() -> String {
        fn digest(tag: u8, bytes: &[u8]) -> String {
            let mut input = b"tacit-v2-list".to_vec();
            input.push(tag);
            input.extend(1u64.to_be_bytes());
            input.extend_from_slice(bytes);
            sha256_hex(&input)
        }
        fn hex(bytes: &[u8]) -> String {
            bytes.iter().map(|b| format!("{b:02x}")).collect()
        }
        let mut movement = [0xbb; 52];
        movement[..20].fill(0xaa);
        let mut totals = [0; 96];
        totals[12..32].fill(0xaa);
        totals[63] = 1;
        totals[80..].copy_from_slice(&100_000_001u128.to_be_bytes());
        let mut words = vec!["00".repeat(32); 18];
        words[0] = "11".repeat(32);
        words[1] = "22".repeat(32);
        words[9] = "33".repeat(32);
        words[15] = digest(6, &movement);
        words[16] = digest(7, &totals);
        json!({
            "chainId": 31337, "lander": starfish::STARFISH_EXAMPLE_LANDER,
            "genesis": format!("0x{}", words[0]), "relation": format!("0x{}", words[9]),
            "count": 1, "blocks": [{
                "publicValues": format!("0x{}", words.concat()), "state": format!("0x{}", words[1]),
                "migrations": format!("0x{}", hex(&movement)), "migrationTotals": format!("0x{}", hex(&totals))
            }]
        })
        .to_string()
    }

    fn snapshot() -> Snapshot {
        let mut results = vec![format!("0x{:064x}", 0); 18];
        results[13..17].fill(format!("0x{:0128x}", 0));
        decode_starfish_live_batch(&results, "fixture", 123).unwrap()
    }

    #[core::prelude::v1::test]
    fn normalizes_only_unix_prefixes() {
        for path in ["unix:/a", "unix:///a", "  unix:/a \t", " /a "] {
            assert_eq!(normalize_tor_proxy(path), "/a");
        }
        let tcp = "socks5h://127.0.0.1:9050";
        assert_eq!(normalize_tor_proxy(&format!(" {tcp} ")), tcp);
    }

    #[core::prelude::v1::test]
    fn empty_vault_load_is_read_only() {
        let tmp = tempfile::tempdir().unwrap();
        let view = build_journal_view(tmp.path(), Utc::now()).unwrap();
        assert_eq!(view.journal.schema_version, 1);
        assert!(view.journal.notes.is_empty());
        assert_eq!(view.active_op_count, 0);
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[core::prelude::v1::test]
    fn import_deduplicates_and_preserves_staged_operations_and_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let now = Utc::now();
        let dims = PolicyDimensions {
            security_profile: SecurityProfile::AnonCloud,
            offline_session_enforced: false,
            ..Default::default()
        };
        PolicyEpochStore::open(dir).observe(dims, now).unwrap();
        let staged = stage_operation(
            dir,
            &StageStarfishOpRequest {
                kind: StarfishOpKind::StarfishExit,
                asset: "ETH".into(),
                amount_human: "0.5".into(),
                destination: "0x0000000000000c9e1d42cbd694a1dd3715e22d83".into(),
                memo: "keep".into(),
                security_profile: SecurityProfile::AnonCloud,
                offline_session_enforced: false,
                approving_principal_id: Some(Uuid::new_v4()),
                approving_device_id: Some("gpui-test".into()),
                max_cost_micro_usd: 100_000,
                binary_sha256: None,
            },
            now,
        )
        .unwrap();

        let raw = archive();
        let (_, added, first) = ingest_verified_archive(dir, &raw, now).unwrap();
        assert_eq!(added, 1);
        assert_eq!(first.journal.notes.len(), 1);
        assert_eq!(first.journal.operations.len(), 1);
        assert_eq!(first.journal.operations[0].op_id, staged.op_id);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = default_starfish_journal_path(dir);
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let (_, added_again, again) = ingest_verified_archive(dir, &raw, now).unwrap();
        assert_eq!(added_again, 0);
        assert_eq!(again.journal.notes.len(), 1);

        let with_snap = record_live_snapshot(dir, snapshot(), now).unwrap();
        assert_eq!(with_snap.journal.last_live_snapshot, Some(snapshot()));
        let after_rm = remove_recovered_note(dir, &first.journal.notes[0].bookmark, now).unwrap();
        assert!(after_rm.journal.notes.is_empty());
        assert_eq!(after_rm.journal.last_live_snapshot, Some(snapshot()));
        assert_eq!(after_rm.journal.operations[0].op_id, staged.op_id);
    }

    #[core::prelude::v1::test]
    fn full_vault_rejects_new_moves_without_overwriting_any_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let now = Utc::now();
        let raw = archive();
        let (_, _, mut view) = ingest_verified_archive(dir, &raw, now).unwrap();
        let mut note = view.journal.notes.pop().unwrap();
        for i in 0..STARFISH_MAX_NOTES {
            note.bookmark = format!("prior-{i}");
            view.journal.notes.push(note.clone());
        }
        let path = default_starfish_journal_path(dir);
        let bytes = serde_json::to_vec(&view.journal).unwrap();
        fs::write(&path, &bytes).unwrap();
        let err = ingest_verified_archive(dir, &raw, now).unwrap_err();
        assert_eq!(err.code, "bookmark_vault_full");
        assert_eq!(fs::read(&path).unwrap(), bytes);
        remove_recovered_note(dir, "prior-0", now).unwrap();
        let (_, added, full) = ingest_verified_archive(dir, &raw, now).unwrap();
        assert_eq!(added, 1);
        assert_eq!(full.journal.notes.len(), STARFISH_MAX_NOTES);
    }

    #[core::prelude::v1::test]
    fn reads_only_bounded_regular_utf8_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("archive.json");
        assert!(read_archive(tmp.path()).is_err());
        fs::write(&path, [0xff]).unwrap();
        assert!(read_archive(&path).is_err());
        fs::write(&path, vec![b' '; starfish::MAX_ARCHIVE_BYTES + 1]).unwrap();
        assert!(read_archive(&path).is_err());
        fs::write(&path, archive()).unwrap();
        assert_eq!(read_archive(&path).unwrap(), archive());
        #[cfg(unix)]
        {
            let link = tmp.path().join("link");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert!(read_archive(&link).is_err());
        }
    }

    #[core::prelude::v1::test]
    fn recovery_advisories_prioritize_escape_over_migration_and_pause() {
        assert_eq!(
            recovery_advisory(None),
            (
                NoticeTone::InfoBlue,
                "Starfish Beta".into(),
                "Check Ethereum via Tor or open a public archive offline.".into()
            )
        );
        let mut snap = snapshot();
        assert!(recovery_advisory(Some(&snap)).2.contains("Ziren and SP1"));
        snap.sp1_active = false;
        assert_eq!(recovery_advisory(Some(&snap)).1, "Verifier offline");
        snap.sp1_active = true;
        snap.dropping_verifier = Some(1);
        snap.drop_at_unix = snap.fetched_at_unix + 7200;
        assert!(recovery_advisory(Some(&snap)).1.contains("Verifier change"));
        snap.frozen = true;
        assert!(recovery_advisory(Some(&snap)).1.contains("frozen"));
        snap.retired = true;
        snap.successor = Some("0x123".into());
        assert!(recovery_advisory(Some(&snap)).1.contains("frozen"));
        snap.stuck = true;
        let (tone, title, _) = recovery_advisory(Some(&snap));
        assert_eq!(tone, NoticeTone::SecurityOrange);
        assert_eq!(title, "Pool frozen");
    }

    #[core::prelude::v1::test]
    fn journal_view_valuations_and_summary_surface_reconcile_and_epoch() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let now = Utc::now();
        let dims = PolicyDimensions {
            security_profile: SecurityProfile::AnonCloud,
            offline_session_enforced: false,
            ..Default::default()
        };
        let policy = PolicyEpochStore::open(dir).observe(dims, now).unwrap();
        let (_, _, pre_snap) = ingest_verified_archive(dir, &archive(), now).unwrap();
        let note = &pre_snap.journal.notes[0];
        assert!(destination_total(note, &pre_snap).contains("1.00000001 ETH"));

        let mut snap = snapshot();
        snap.pools[0].symbol = "ETH".into();
        snap.pools[0].share_price_e6 = 1_250_000;
        let with_snap = record_live_snapshot(dir, snap, now).unwrap();
        let val = destination_total(&with_snap.journal.notes[0], &with_snap);
        assert!(val.contains("1.00000001 ETH"), "got: {val}");

        let op = stage_operation(
            dir,
            &StageStarfishOpRequest {
                kind: StarfishOpKind::StarfishDeposit,
                asset: "ETH".into(),
                amount_human: "1.0".into(),
                destination: String::new(),
                memo: String::new(),
                security_profile: SecurityProfile::AnonCloud,
                offline_session_enforced: false,
                approving_principal_id: Some(Uuid::new_v4()),
                approving_device_id: Some("gpui-test".into()),
                max_cost_micro_usd: 100_000,
                binary_sha256: None,
            },
            now,
        )
        .unwrap();
        revalidate_operation_for_execution(dir, &op.op_id, SecurityProfile::AnonCloud, false, now)
            .unwrap();
        let (reconciled_view, touched) = reconcile_interrupted_operations(dir, now).unwrap();
        assert_eq!(touched, 1);
        let summary = journal_summary_line(&reconciled_view, Some(touched));
        assert!(summary.contains("1 saved"));
        assert!(summary.contains("1 active"));
        assert!(summary.contains("1 need review"));
        assert_eq!(reconciled_view.live_policy_epoch, Some(policy.policy_epoch));
    }

    fn vanity(bits: u8, zeros: u8) -> VanityBatchResult {
        VanityBatchResult {
            scheme: VanityScheme::TacitCreate3,
            salt: "fixture".into(),
            predicted_address: "0x123".into(),
            leading_zero_bits: bits,
            leading_zero_bytes: bits / 8,
            total_zero_bytes: zeros,
            calldata_gas_saved: u32::from(zeros) * 12,
            iterations_run: 512,
            next_nonce: 512,
            elapsed_ms: 1,
        }
    }

    #[core::prelude::v1::test]
    fn vanity_breaks_ties_by_total_zero_bytes() {
        let best = vanity(10, 2);
        assert!(vanity_is_better(&best, None));
        assert!(!vanity_is_better(&best, Some(&best)));
        assert!(!vanity_is_better(&vanity(9, 4), Some(&best)));
        assert!(vanity_is_better(&vanity(11, 1), Some(&best)));
        assert!(vanity_is_better(&vanity(10, 3), Some(&best)));
    }

    #[core::prelude::v1::test]
    fn teardown_cancels_both_reads_and_clears_sensitive_state_on_disconnect() {
        let tmp = tempfile::tempdir().unwrap();
        let (_, _, mut view) = ingest_verified_archive(tmp.path(), &archive(), Utc::now()).unwrap();
        view.journal.last_live_snapshot = Some(snapshot());
        let mut state = TacitUiState {
            prover_binary_verified: true,
            pq_report: Some(PqCoverageReport {
                account: "0x123".into(),
                registry: ERC8810_PQ_REGISTRY.into(),
                fetched_at_unix: 123,
                protected_count: 0,
                total_chains: 4,
                contested_count: 0,
                chains: vec![],
            }),
            live_req: Some((1, "test-live".into())),
            pq_req: Some((2, "test-pq".into())),
            archive_summary: "1 saved".into(),
            journal_view: Some(view.into()),
            contracts_expanded: true,
            vanity_best: Some(vanity(10, 2)),
            vanity_iterations: 512,
            ..Default::default()
        };
        state.teardown(false);
        assert!(state.live_req.is_none() && state.pq_req.is_none());
        assert!(state.prover_binary_verified && state.journal_view.is_some());
        assert!(
            state
                .journal_view
                .as_ref()
                .unwrap()
                .journal
                .last_live_snapshot
                .is_some()
                && state.pq_report.is_some()
        );
        assert!(state.journal_view.is_some());
        assert_eq!(state.vanity_iterations, 512);
        state.teardown(true);
        assert!(!state.prover_binary_verified && !state.contracts_expanded);
        assert!(state.pq_report.is_none());
        assert!(state.journal_view.is_none());
        assert!(state.archive_summary.is_empty());
        assert!(state.vanity_best.is_none());
        assert_eq!(state.vanity_iterations, 0);
    }
}
