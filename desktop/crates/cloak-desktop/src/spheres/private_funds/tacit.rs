use super::rail_panels::{RailPanel, funds_session_open};
use super::*;
use cloak_core::starfish::{self, QUANTUM_STATUS_NOTICE};
use cloak_core::starfish_journal::{
    self, StarfishJournalView, StarfishOpPhase, StarfishOpRecord, StarfishRecoveredNote,
};
use cloak_core::starfish_live::{StarfishLiveSnapshot as Snapshot, *};
use cloak_desktop_service::domains::wallet_review::read_starfish_archive_file;
use cloak_ui_kit::{Btn, FormPageBuilder, Format, MetricItem, Row, UiSurface};
use std::sync::Arc;

fn read_archive(path: &Path) -> anyhow::Result<String> {
    read_starfish_archive_file(path).map_err(anyhow::Error::msg)
}

fn normalize_tor_proxy(raw: &str) -> &str {
    let s = raw.trim();
    s.strip_prefix("unix://")
        .or_else(|| s.strip_prefix("unix:"))
        .unwrap_or(s)
}

fn note_valuation_summary(
    note: &StarfishRecoveredNote,
    view: Option<&StarfishJournalView>,
) -> String {
    if let Some(rows) = view
        .and_then(|v| v.valuations_by_bookmark.get(&note.bookmark))
        .filter(|r| !r.is_empty())
    {
        return rows
            .iter()
            .map(|r| {
                format!(
                    "≈ {} (share {} · {})",
                    r.estimated_asset_formatted,
                    r.live_share_price_formatted,
                    r.live_yield_formatted
                )
            })
            .collect::<Vec<_>>()
            .join(" · ");
    }
    note.totals
        .iter()
        .map(|(a, raw)| format!("{raw} {a} share units"))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn op_phase_label(phase: StarfishOpPhase) -> &'static str {
    use StarfishOpPhase as P;
    match phase {
        P::Staged => "Staged (V3)",
        P::AwaitingExecution => "Awaiting Execution",
        P::Submitted => "Submitted",
        P::Executed => "Executed",
        P::Confirmed => "Confirmed",
        P::Cancelled => "Cancelled",
        P::Failed => "Failed",
        P::StalePosture => "Stale Posture",
    }
}

fn journal_summary_line(view: &StarfishJournalView, reconciled: Option<usize>) -> String {
    let mut parts = vec![format!("{} saved", view.journal.notes.len())];
    if view.active_op_count > 0 {
        parts.push(format!("{} active ops", view.active_op_count));
    } else if !view.journal.operations.is_empty() {
        parts.push(format!("{} logged ops", view.journal.operations.len()));
    }
    if view.needs_reconcile_count > 0 {
        parts.push(format!("{} to reconcile", view.needs_reconcile_count));
    }
    if let Some(n) = reconciled.filter(|&n| n > 0) {
        parts.push(format!("reconciled {n}"));
    }
    if let Some(ep) = view.live_policy_epoch {
        parts.push(format!("policy epoch {ep}"));
    }
    parts.join(" · ")
}

fn recovery_advisory(
    snap: Option<&Snapshot>,
    note_count: usize,
) -> (NoticeTone, &'static str, String) {
    let (title, warn) = (
        "STARFISH V2 Exodus & Successor Advisory",
        NoticeTone::SecurityOrange,
    );
    let Some((s, adv)) = snap.and_then(|s| {
        starfish_journal::build_recovery_advisory(Some(s), note_count).map(|a| (s, a))
    }) else {
        return (NoticeTone::InfoBlue, title, QUANTUM_STATUS_NOTICE.into());
    };
    if adv.ready_for_exodus {
        (warn, "STARFISH V2 Escape Hatch Open", adv.next_step)
    } else if s.retired {
        (warn, "Successor Migration", adv.next_step)
    } else if adv.pool_frozen {
        (warn, "STARFISH V2 Paused", adv.next_step)
    } else if adv.dropping_verifier.is_some() {
        let left = s.drop_at_unix.saturating_sub(s.fetched_at_unix);
        (
            warn,
            "Verifier Drop",
            format!("7-day · {left}s left · {}", adv.next_step),
        )
    } else if !(s.ziren_active && s.sp1_active) {
        (
            warn,
            "Reduced Verification",
            "A proof verifier leg is inactive on-chain.".into(),
        )
    } else {
        (
            NoticeTone::InfoBlue,
            title,
            format!("Ziren WHIR + SP1 active · {}", adv.next_step),
        )
    }
}

fn vanity_is_better(cand: &VanityBatchResult, best: Option<&VanityBatchResult>) -> bool {
    let key = |r: &VanityBatchResult| (r.leading_zero_bits, r.total_zero_bytes);
    best.is_none_or(|b| key(cand) > key(b))
}

type Request = Option<(u64, Arc<str>)>;

#[derive(Default, Clone)]
pub(super) struct TacitUiState {
    pub(super) pool_mining_opt_in: bool,
    prover_binary_verified: bool,
    live_snapshot: Option<Snapshot>,
    pq_report: Option<PqCoverageReport>,
    live_req: Request,
    pq_req: Request,
    vault_req: Request,
    journal_view: Option<StarfishJournalView>,
    archive_summary: String,
    vault_loaded: bool,
    contracts_expanded: bool,
    vanity_best: Option<VanityBatchResult>,
    vanity_iterations: u64,
}

#[derive(Clone)]
enum Job {
    Live,
    Pq,
    Load,
    Reconcile,
    Import,
    Remove(String),
}

impl TacitUiState {
    pub(super) fn cancel_in_flight(&mut self) {
        for (_, id) in [self.live_req.take(), self.pq_req.take()]
            .into_iter()
            .flatten()
        {
            cancel_live_request(&id);
        }
        self.vault_req = None;
    }

    pub(super) fn teardown(&mut self, hard: bool) {
        self.cancel_in_flight();
        self.pool_mining_opt_in = false;
        if hard {
            *self = Self::default();
        }
    }

    fn apply_journal_view(&mut self, view: StarfishJournalView, reconciled: Option<usize>) {
        self.vault_loaded = true;
        if self.live_snapshot.is_none() {
            self.live_snapshot
                .clone_from(&view.journal.last_live_snapshot);
        }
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
    Status(Snapshot, StarfishJournalView),
    Coverage(PqCoverageReport),
    Journal(StarfishJournalView, Option<usize>),
}

fn tacit_btn(
    id: impl Into<ElementId>,
    label: &'static str,
    dis: bool,
    job: Job,
    cx: &Context<WorkspaceWindow>,
) -> gpui_kit::component::button::Button {
    Btn::of(
        id,
        label,
        Btn::Ghost,
        dis,
        cx.listener(move |t, _, _, cx| t.run_tacit(job.clone(), cx)),
    )
}

impl WorkspaceWindow {
    fn run_tacit(&self, job: Job, cx: &mut Context<Self>) {
        let (net, slot): (bool, fn(&mut TacitUiState) -> &mut Request) = match job {
            Job::Live => (true, |t| &mut t.live_req),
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
        let Ok(snap0) = self.service.snapshot() else {
            return;
        };
        let (sgen, epoch) = (snap0.service_generation, snap0.policy_epoch);
        if snap0.locked || (net && (!funds_session_open(&snap0) || !snap0.tor_available)) {
            return s.set_error(Format::pick(
                net,
                "Unlock Private Funds and connect Tor first.",
                "Unlock Private Funds first.",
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
                    && (s.service_generation, s.policy_epoch) == (sgen, epoch)
                    && (!net || (funds_session_open(s) && s.tor_available))
            })
        };
        let picker = matches!(job, Job::Import).then(|| {
            cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some("Import Archive".into()),
            })
        });
        let work = async move {
            let valid = || current(&svc).filter(|_| active.strong_count() > 0);
            let live = valid().ok_or("Session changed.")?;
            let reply = match job {
                Job::Import => {
                    let picked = picker.ok_or("Cannot open file picker.")?.await;
                    let Some(paths) = picked.unwrap_or(Ok(None)).map_err(|e| e.to_string())? else {
                        return Ok(None);
                    };
                    let path = paths.first().ok_or("Select an archive.")?;
                    valid().ok_or("Session changed.")?;
                    let raw = read_archive(path).map_err(|e| e.to_string())?;
                    Reply::Journal(
                        svc.tacit_ingest_archive(&raw).map_err(|e| e.message)?.2,
                        None,
                    )
                }
                Job::Load => Reply::Journal(svc.tacit_journal_view().map_err(|e| e.message)?, None),
                Job::Reconcile => {
                    let (v, n) = svc.tacit_reconcile_journal().map_err(|e| e.message)?;
                    Reply::Journal(v, Some(n))
                }
                Job::Remove(k) => {
                    Reply::Journal(svc.tacit_remove_note(&k).map_err(|e| e.message)?, None)
                }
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
                                .tacit_record_live_snapshot(snap.clone())
                                .map_err(|e| e.message)?;
                            Reply::Status(snap, v)
                        }
                    }
                }
            };
            Ok::<_, String>(Some(reply))
        };
        cx.spawn(async move |weak, cx| {
            let result = cx.background_executor().spawn(work).await;
            let _ = weak.update(cx, |this, cx| {
                this.pf_update(cx, |s| {
                    let t = &mut s.tacit;
                    if slot(t).take_if(|(q, _)| *q == seq).is_none()
                        || s.ui_generation != ui_gen
                        || current(&this.service).is_none()
                    {
                        return;
                    }
                    match result {
                        Ok(Some(Reply::Status(snap, view))) => {
                            t.live_snapshot = Some(snap);
                            t.apply_journal_view(view, None);
                        }
                        Ok(Some(Reply::Coverage(r))) => t.pq_report = Some(r),
                        Ok(Some(Reply::Journal(view, n))) => t.apply_journal_view(view, n),
                        Ok(None) => return,
                        Err(e) => return s.set_error(e),
                    }
                    s.error_banner = None;
                })
            });
        })
        .detach();
    }

    pub(super) fn panel_tacit_view(
        &self,
        panel: RailPanel<'_>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (st, sess) = (panel.state, panel.session);
        let (t, locked) = (&st.tacit, sess.locked);
        let blocked = !panel.policy.network_allowed || !sess.tor_available;
        let can_pool =
            panel.policy.network_allowed && sess.security_profile == SecurityProfile::PrivateCloud;
        let view = t.journal_view.as_ref();
        let snap = t
            .live_snapshot
            .as_ref()
            .or_else(|| view.and_then(|v| v.journal.last_live_snapshot.as_ref()));
        let notes: &[StarfishRecoveredNote] = view.map_or(&[], |v| v.journal.notes.as_slice());
        let ops: &[StarfishOpRecord] = view.map_or(&[], |v| v.journal.operations.as_slice());
        let mut rows = vec![self.rail_runtime_status_row(st, cx)];
        let mut metrics = Vec::new();
        let mut pools = "Check pool balances and limits over Tor.".to_owned();
        if let Some(s) = snap {
            let active = ["None", "Ziren", "SP1", "Ziren + SP1"]
                [s.ziren_active as usize + 2 * s.sp1_active as usize];
            metrics = vec![
                MetricItem::new("Block Height", s.height.to_string())
                    .subtitle("STARFISH")
                    .primary(),
                MetricItem::new("Pending Queue", s.pending_queue.to_string()).subtitle("Moves"),
                MetricItem::new("Verifiers", active).subtitle("Active"),
                MetricItem::new("Staked Seats", s.staked_seats.to_string()).subtitle("Seats"),
            ];
            pools = format!(
                "Last checked {}",
                chrono::DateTime::from_timestamp(s.fetched_at_unix as i64, 0).unwrap_or_default()
            );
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
        let fetch = Format::pick(t.live_req.is_some(), "Cancel", "Fetch Live via Tor");
        rows.push(Row::sub(
            "STARFISH V2 Pools",
            pools,
            tacit_btn("tacit-live", fetch, blocked, Job::Live, cx),
            cx,
        ));
        let count = Format::pick(t.vault_loaded, &t.archive_summary, "Vault not loaded");
        let mut detail = format!("{count} · Archive checks exclude Ziren and SP1 proofs.");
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
        let vault_btns = [
            ("tacit-load", "Load Vault", Job::Load),
            ("tacit-reconcile", "Reconcile", Job::Reconcile),
            ("tacit-import", "Import Archive…", Job::Import),
        ];
        let actions = UiSurface::bar()
            .children(vault_btns.map(|(id, l, j)| tacit_btn(id, l, locked, j, cx)))
            .child(toggle);
        rows.push(Row::selectable(
            "tacit-pinned-contracts",
            "Bookmark Vault (0600) & Contracts",
            detail,
            false,
            actions,
            cx,
        ));
        for (i, note) in notes.iter().enumerate() {
            let dest = Format::middle_truncate(&note.destination, 16);
            let rm = tacit_btn(
                format!("tacit-remove-{i}"),
                "Remove",
                locked,
                Job::Remove(note.bookmark.clone()),
                cx,
            );
            rows.push(Row::sub(
                format!("Block {} · Move {} · {dest}", note.block, note.position),
                note_valuation_summary(note, view),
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
            rows.push(Row::kv_sub(
                format!("{} · {ph}", op.kind.op_key()),
                sub,
                ph,
                cx,
            ));
        }
        let addr = st.recipient_draft.trim();
        let mut pq = "Check an Ethereum address on four chains via Tor.".to_owned();
        if let Some(r) = t
            .pq_report
            .as_ref()
            .filter(|r| r.account.eq_ignore_ascii_case(addr))
        {
            pq = format!("{} / {} protected", r.protected_count, r.total_chains);
            if r.contested_count > 0 {
                pq += &format!(" · {} contested", r.contested_count);
            }
            for c in &r.chains {
                pq += &format!("\n{}: {}", c.chain_name, c.status);
            }
        }
        let pq_lbl = Format::pick(t.pq_req.is_some(), "Cancel", "Check via Tor");
        rows.push(Row::sub(
            "ERC-8810 PQ Backup",
            pq,
            tacit_btn("tacit-pq", pq_lbl, blocked, Job::Pq, cx),
            cx,
        ));
        rows.push(Row::field_strip([match &st.inputs {
            Some(inp) => UiSurface::flex_input("tacit-address", 260., &inp.recipient, false)
                .into_any_element(),
            None => self.edit_inputs("tacit-edit", "Enter Address…", cx),
        }]));
        let mut best = format!("Factory {CREATEX_FACTORY} · {} salts", t.vanity_iterations);
        if let Some(r) = &t.vanity_best {
            best += &format!(
                "\n{} · {} zero bits · ~{} gas saved\nSalt {}",
                r.predicted_address, r.leading_zero_bits, r.calldata_gas_saved, r.salt
            );
        }
        let mine_btn = self.state_button("tacit-vanity-step", "Mine 512 Salts", locked, mine, cx);
        rows.push(Row::selectable(
            "tacit-vanity-best-readout",
            "CreateX Vanity Salt Miner",
            best,
            true,
            mine_btn,
            cx,
        ));
        let pool = self.state_button(
            "tacit-pool-optin",
            Format::pick(t.pool_mining_opt_in, "Pool Opt-In On", "Local Only"),
            !can_pool,
            |s| s.tacit.pool_mining_opt_in ^= true,
            cx,
        );
        const DIRS: &[&str] = &["tacit", "binaries", ""];
        let verify = self.verify_button(
            "tacit-verify-prover",
            ("Binary Verified", "Verify Local Binary"),
            (t.prover_binary_verified, Btn::Primary, locked),
            |w| w.verify_sidecar("CLOAK_TACIT_PROVER_BIN", "tacit-prover", DIRS),
            |s, ok| s.tacit.prover_binary_verified = ok,
            cx,
        );
        rows.push(Row::sub(
            "Local tacit-prover Binary",
            "Verifies the installed tacit-prover binary against the bundled SHA-256 manifest. \
             Subprocess launch is not enabled in GPUI yet.",
            Btn::pair(pool, verify),
            cx,
        ));
        let (tone, title, body) = recovery_advisory(snap, notes.len());
        FormPageBuilder::new("tacit-panel")
            .gap(12.)
            .banner(tone, title, Some(body.into()), cx)
            .when(!metrics.is_empty(), |p| p.metrics(metrics, cx))
            .bare_section("tacit-core-group", cx)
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
        let mut results = vec![format!("0x{:064x}", 0); 22];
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
        let path = default_starfish_journal_path(dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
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
            recovery_advisory(None, 0),
            (
                NoticeTone::InfoBlue,
                "STARFISH V2 Exodus & Successor Advisory",
                starfish::QUANTUM_STATUS_NOTICE.into()
            )
        );
        let mut snap = snapshot();
        assert!(
            recovery_advisory(Some(&snap), 1)
                .2
                .contains("Ziren WHIR + SP1")
        );
        snap.sp1_active = false;
        assert_eq!(recovery_advisory(Some(&snap), 1).1, "Reduced Verification");
        snap.sp1_active = true;
        snap.dropping_verifier = Some(1);
        snap.drop_at_unix = snap.fetched_at_unix + 7200;
        assert!(recovery_advisory(Some(&snap), 1).2.contains("7-day"));
        snap.frozen = true;
        assert!(recovery_advisory(Some(&snap), 1).1.contains("Paused"));
        snap.retired = true;
        snap.successor = Some("0x123".into());
        assert!(recovery_advisory(Some(&snap), 1).2.contains("0x123"));
        snap.stuck = true;
        let (tone, title, _) = recovery_advisory(Some(&snap), 1);
        assert_eq!(tone, NoticeTone::SecurityOrange);
        assert_eq!(title, "STARFISH V2 Escape Hatch Open");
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
        assert!(note_valuation_summary(note, Some(&pre_snap)).contains("100000001 ETH"));

        let mut snap = snapshot();
        snap.pools[0].symbol = "ETH".into();
        snap.pools[0].share_price_e6 = 1_250_000;
        let with_snap = record_live_snapshot(dir, snap, now).unwrap();
        let val = note_valuation_summary(&with_snap.journal.notes[0], Some(&with_snap));
        assert!(val.contains("1.25000001 ETH"), "got: {val}");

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
        assert!(summary.contains("1 active ops"));
        assert!(summary.contains("1 to reconcile"));
        assert!(summary.contains(&format!("policy epoch {}", policy.policy_epoch)));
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
        let (_, _, view) = ingest_verified_archive(tmp.path(), &archive(), Utc::now()).unwrap();
        let mut state = TacitUiState {
            pool_mining_opt_in: true,
            prover_binary_verified: true,
            live_snapshot: Some(snapshot()),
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
            vault_loaded: true,
            journal_view: Some(view),
            contracts_expanded: true,
            vanity_best: Some(vanity(10, 2)),
            vanity_iterations: 512,
            ..Default::default()
        };
        state.teardown(false);
        assert!(!state.pool_mining_opt_in);
        assert!(state.live_req.is_none() && state.pq_req.is_none());
        assert!(state.prover_binary_verified && state.vault_loaded);
        assert!(state.live_snapshot.is_some() && state.pq_report.is_some());
        assert!(state.journal_view.is_some());
        assert_eq!(state.vanity_iterations, 512);
        state.teardown(true);
        assert!(!state.prover_binary_verified && !state.contracts_expanded);
        assert!(state.live_snapshot.is_none() && state.pq_report.is_none());
        assert!(state.journal_view.is_none());
        assert!(state.archive_summary.is_empty());
        assert!(!state.vault_loaded);
        assert!(state.vanity_best.is_none());
        assert_eq!(state.vanity_iterations, 0);
    }
}
