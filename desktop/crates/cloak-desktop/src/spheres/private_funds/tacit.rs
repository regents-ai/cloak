use super::rail_panels::{RailPanel, funds_session_open};
use super::*;
use cloak_core::starfish::{self, MAX_ARCHIVE_BYTES as LIMIT, QUANTUM_STATUS_NOTICE};
use cloak_core::starfish_journal::{
    self, StarfishJournalView, StarfishOpPhase, StarfishOpRecord, StarfishRecoveredNote,
};
use cloak_core::starfish_live::{StarfishLiveSnapshot as Snapshot, *};
use cloak_desktop_service::domains::wallet_review::custody_bridge::probe_private_funds_tor_socks;
use cloak_ui_kit::{Btn, FormPageBuilder, Format, MetricItem, Row, UiSurface};
use std::{io::Read, sync::Arc};

fn read_archive(path: &Path) -> anyhow::Result<String> {
    cloak_core::storage::reject_symlink_path(path)?;
    let m = path.symlink_metadata()?;
    anyhow::ensure!(m.is_file() && !m.is_symlink(), "Choose a file.");
    let file = std::fs::File::open(path)?;
    anyhow::ensure!(file.metadata()?.is_file(), "Choose a file.");
    let raw = std::io::read_to_string(file.take((LIMIT + 1) as u64))?;
    anyhow::ensure!(raw.len() <= LIMIT, "Choose an archive up to 1 MiB.");
    Ok(raw)
}

fn normalize_tor_proxy(raw: &str) -> &str {
    let s = raw.trim();
    let path = s.strip_prefix("unix://").or(s.strip_prefix("unix:"));
    path.unwrap_or(s)
}

fn note_valuation_summary(
    note: &StarfishRecoveredNote,
    view: Option<&StarfishJournalView>,
) -> String {
    if let Some(rows) = view.and_then(|v| v.valuations_by_bookmark.get(&note.bookmark))
        && !rows.is_empty()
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
        .map(|(asset, raw)| format!("{raw} {asset} share units"))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn op_phase_label(phase: StarfishOpPhase) -> &'static str {
    match phase {
        StarfishOpPhase::Staged => "Staged (V3)",
        StarfishOpPhase::AwaitingExecution => "Awaiting Execution",
        StarfishOpPhase::Submitted => "Submitted",
        StarfishOpPhase::Executed => "Executed",
        StarfishOpPhase::Confirmed => "Confirmed",
        StarfishOpPhase::Cancelled => "Cancelled",
        StarfishOpPhase::Failed => "Failed",
        StarfishOpPhase::StalePosture => "Stale Posture",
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
    let title = "STARFISH V2 Exodus & Successor Advisory";
    let Some((s, adv)) = snap.and_then(|s| {
        starfish_journal::build_recovery_advisory(Some(s), note_count).map(|adv| (s, adv))
    }) else {
        return (NoticeTone::InfoBlue, title, QUANTUM_STATUS_NOTICE.into());
    };
    if adv.ready_for_exodus {
        (
            NoticeTone::SecurityOrange,
            "STARFISH V2 Escape Hatch Open",
            adv.next_step,
        )
    } else if s.retired {
        (
            NoticeTone::SecurityOrange,
            "Successor Migration",
            adv.next_step,
        )
    } else if adv.pool_frozen {
        (
            NoticeTone::SecurityOrange,
            "STARFISH V2 Paused",
            adv.next_step,
        )
    } else if adv.dropping_verifier.is_some() {
        let left = s.drop_at_unix.saturating_sub(s.fetched_at_unix);
        (
            NoticeTone::SecurityOrange,
            "Verifier Drop",
            format!("7-day · {left}s left · {}", adv.next_step),
        )
    } else if !(s.ziren_active && s.sp1_active) {
        (
            NoticeTone::SecurityOrange,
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
        let pending = [self.live_req.take(), self.pq_req.take()];
        for (_, id) in pending.into_iter().flatten() {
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
            self.live_snapshot = view.journal.last_live_snapshot.clone();
        }
        self.archive_summary = journal_summary_line(&view, reconciled);
        self.journal_view = Some(view);
    }
}

fn vanity_is_better(res: &VanityBatchResult, best: Option<&VanityBatchResult>) -> bool {
    let score = |r: &VanityBatchResult| (r.leading_zero_bits, r.total_zero_bytes);
    best.is_none_or(|b| score(res) > score(b))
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

impl WorkspaceWindow {
    fn run_tacit(&self, job: Job, cx: &mut Context<Self>) {
        let (network, slot): (bool, fn(&mut TacitUiState) -> &mut Request) = match job {
            Job::Live => (true, |t| &mut t.live_req),
            Job::Pq => (true, |t| &mut t.pq_req),
            _ => (false, |t| &mut t.vault_req),
        };
        cx.notify();
        let registry = cx.default_global::<state::PrivateFundsUiRegistry>();
        let s = registry.0.entry_mut(&self.window_id);
        if network && let Some((_, old)) = slot(&mut s.tacit).take() {
            return cancel_live_request(&old);
        }
        let Ok(snap0) = self.service.snapshot() else {
            return;
        };
        let (sgen, epoch) = (snap0.service_generation, snap0.policy_epoch);
        if snap0.locked || (network && (!funds_session_open(&snap0) || !snap0.tor_available)) {
            let tor = "Unlock Private Funds and connect Tor first.";
            return s.set_error(Format::pick(network, tor, "Unlock Private Funds first."));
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
                    && (!network || (funds_session_open(s) && s.tor_available))
            })
        };
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import Archive".into()),
        };
        let picker = matches!(job, Job::Import).then(|| cx.prompt_for_paths(options));
        let work = async move {
            let dir = &svc.data_dir();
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
                    let (_, _, view) = svc.tacit_ingest_archive(&raw).map_err(|e| e.message)?;
                    Reply::Journal(view, None)
                }
                Job::Load => {
                    let view = svc.tacit_journal_view().map_err(|e| e.message)?;
                    Reply::Journal(view, None)
                }
                Job::Reconcile => {
                    let (view, touched) = svc.tacit_reconcile_journal().map_err(|e| e.message)?;
                    Reply::Journal(view, Some(touched))
                }
                Job::Remove(key) => {
                    let view = svc.tacit_remove_note(&key).map_err(|e| e.message)?;
                    Reply::Journal(view, None)
                }
                Job::Live | Job::Pq => {
                    let endpoint = probe_private_funds_tor_socks(dir);
                    let tor = endpoint.as_deref().map(normalize_tor_proxy);
                    let (rt, rid) = (svc.runtime_bridge(), Some(id.as_str()));
                    let (profile, off) = (live.security_profile, live.offline_session_enforced);
                    if matches!(job, Job::Pq) {
                        let check = fetch_pq_coverage(profile, off, tor, &addr, rid);
                        Reply::Coverage(rt.block_on(check).map_err(|e| e.message)?)
                    } else {
                        let fetch = fetch_starfish_live_status(profile, off, tor, rid);
                        let snap = rt.block_on(fetch).map_err(|e| e.message)?;
                        valid().ok_or("Request cancelled.")?;
                        let view = svc
                            .tacit_record_live_snapshot(snap.clone())
                            .map_err(|e| e.message)?;
                        Reply::Status(snap, view)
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
                    let done = slot(t).take_if(|(q, _)| *q == seq);
                    let valid = current(&this.service).is_some();
                    if done.is_none() || s.ui_generation != ui_gen || !valid {
                        return;
                    }
                    match result {
                        Ok(Some(Reply::Status(snap, view))) => {
                            t.live_snapshot = Some(snap);
                            t.apply_journal_view(view, None);
                        }
                        Ok(Some(Reply::Coverage(r))) => t.pq_report = Some(r),
                        Ok(Some(Reply::Journal(view, reconciled))) => {
                            t.apply_journal_view(view, reconciled);
                        }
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
        let c_lbl = Format::pick(t.contracts_expanded, "Hide Contracts", "Show Contracts");
        let flip_c = |s: &mut PrivateFundsUiState| s.tacit.contracts_expanded ^= true;
        let toggle = self.state_button("tacit-contracts", c_lbl, false, flip_c, cx);
        let action = |id: &str, label: &'static str, disabled, job: Job| {
            let run = cx.listener(move |this, _, _, cx| this.run_tacit(job.clone(), cx));
            Btn::of(id.to_owned(), label, Btn::Ghost, disabled, run)
        };
        let mut pools = "Check pool balances and limits over Tor.".to_owned();
        if let Some(s) = snap {
            let legs = ["None", "Ziren", "SP1", "Ziren + SP1"];
            let active = legs[s.ziren_active as usize + 2 * s.sp1_active as usize];
            metrics = vec![
                MetricItem::new("Block Height", s.height.to_string())
                    .subtitle("STARFISH")
                    .primary(),
                MetricItem::new("Pending Queue", s.pending_queue.to_string()).subtitle("Moves"),
                MetricItem::new("Verifiers", active).subtitle("Active"),
                MetricItem::new("Staked Seats", s.staked_seats.to_string()).subtitle("Seats"),
            ];
            let checked = chrono::DateTime::from_timestamp(s.fetched_at_unix as i64, 0);
            pools = format!("Last checked {}", checked.unwrap_or_default());
            for p in &s.pools {
                let (a, pl, cp) = (&p.symbol, &p.pool_formatted, &p.cap_formatted);
                let (pr, yl) = (&p.share_price_formatted, &p.yield_formatted);
                pools += &format!("\n{a} {pl}/{cp} · share {pr} · yield {yl}");
            }
        }
        let fetch = Format::pick(t.live_req.is_some(), "Cancel", "Fetch Live via Tor");
        let live = action("tacit-live", fetch, blocked, Job::Live);
        rows.push(Row::sub("STARFISH V2 Pools", pools, live, cx));
        let count = Format::pick(t.vault_loaded, &t.archive_summary, "Vault not loaded");
        let mut detail = format!("{count} · Archive checks exclude Ziren and SP1 proofs.");
        if t.contracts_expanded {
            for c in starfish::registry_snapshot().contracts {
                detail += &format!("\n{} · {}", c.label, c.address);
            }
        }
        let actions = UiSurface::bar()
            .child(action("tacit-load", "Load Vault", locked, Job::Load))
            .child(action(
                "tacit-reconcile",
                "Reconcile",
                locked,
                Job::Reconcile,
            ))
            .child(action(
                "tacit-import",
                "Import Archive…",
                locked,
                Job::Import,
            ))
            .child(toggle);
        let ttl = "Bookmark Vault (0600) & Contracts";
        rows.push(Row::selectable(
            "tacit-pinned-contracts",
            ttl,
            detail,
            false,
            actions,
            cx,
        ));
        for (i, note) in notes.iter().enumerate() {
            let job = Job::Remove(note.bookmark.clone());
            let rm = action(&format!("tacit-remove-{i}"), "Remove", locked, job);
            let dest = Format::middle_truncate(&note.destination, 16);
            let t = format!("Block {} · Move {} · {dest}", note.block, note.position);
            rows.push(Row::sub(t, note_valuation_summary(note, view), rm, cx));
        }
        for op in ops.iter().take(8) {
            let dest = Format::middle_truncate(&op.destination, 16);
            let ph = op_phase_label(op.phase);
            let mut sub = format!(
                "{} {} → {dest} · epoch {}",
                op.amount_human, op.asset, op.approval_binding.policy_epoch
            );
            if op.needs_reconcile_on_reopen {
                sub += " · Interrupted — reconcile before retry";
            } else if let Some(ref err) = op.error_message {
                sub += &format!(" · {err}");
            }
            let key = format!("{} · {ph}", op.kind.op_key());
            rows.push(Row::kv_sub(key, sub, ph, cx));
        }
        let addr = st.recipient_draft.trim();
        let mut pq = "Check an Ethereum address on four chains via Tor.".to_owned();
        let same = |r: &&PqCoverageReport| r.account.eq_ignore_ascii_case(addr);
        if let Some(r) = t.pq_report.as_ref().filter(same) {
            pq = format!("{} / {} protected", r.protected_count, r.total_chains);
            if r.contested_count > 0 {
                pq += &format!(" · {} contested", r.contested_count);
            }
            for c in &r.chains {
                pq += &format!("\n{}: {}", c.chain_name, c.status);
            }
        }
        let pq_l = Format::pick(t.pq_req.is_some(), "Cancel", "Check via Tor");
        let check = action("tacit-pq", pq_l, blocked, Job::Pq);
        rows.push(Row::sub("ERC-8810 PQ Backup", pq, check, cx));
        rows.push(match &st.inputs {
            Some(inp) => Row::field_strip([UiSurface::flex_input(
                "tacit-address",
                260.,
                &inp.recipient,
                false,
            )
            .into_any_element()]),
            None => Row::field_strip([self.edit_inputs("tacit-edit", "Enter Address…", cx)]),
        });
        let mut best = format!("Factory {CREATEX_FACTORY} · {} salts", t.vanity_iterations);
        if let Some(r) = &t.vanity_best {
            let (bits, gas) = (r.leading_zero_bits, r.calldata_gas_saved);
            let (addr, salt) = (&r.predicted_address, &r.salt);
            best += &format!("\n{addr} · {bits} zero bits · ~{gas} gas saved\nSalt {salt}");
        }
        let step = self.state_button("tacit-vanity-step", "Mine 512 Salts", locked, mine, cx);
        let (vid, vttl) = ("tacit-vanity-best-readout", "CreateX Vanity Salt Miner");
        rows.push(Row::selectable(vid, vttl, best, true, step, cx));
        let p_lbl = Format::pick(t.pool_mining_opt_in, "Pool Opt-In On", "Local Only");
        let flip_p = |s: &mut PrivateFundsUiState| s.tacit.pool_mining_opt_in ^= true;
        let pool = self.state_button("tacit-pool-optin", p_lbl, !can_pool, flip_p, cx);
        const DIRS: &[&str] = &["tacit", "binaries", ""];
        let chk = |w: &Self| w.verify_sidecar("CLOAK_TACIT_PROVER_BIN", "tacit-prover", DIRS);
        let rec = |s: &mut PrivateFundsUiState, ok| s.tacit.prover_binary_verified = ok;
        let lbls = ("Binary Verified", "Verify Local Binary");
        let flgs = (t.prover_binary_verified, Btn::Primary, locked);
        let verify = self.verify_button("tacit-verify-prover", lbls, flgs, chk, rec, cx);
        let sub = "Verifies the installed tacit-prover binary against the bundled SHA-256 \
                   manifest. Subprocess launch is not enabled in GPUI yet.";
        let buttons = Btn::pair(pool, verify);
        rows.push(Row::sub("Local tacit-prover Binary", sub, buttons, cx));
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
