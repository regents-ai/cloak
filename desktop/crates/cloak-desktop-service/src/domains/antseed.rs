//! Cross-platform Antseed Buyer/Seller process supervisor, live `runtime-health.json` writer,
//! OS-owner-presence + `ApprovalBindingV3` verifier repair & wallet/ANTS execution, Try/Ask,
//! and native pure-Rust Colony lifecycle coordination for `DesktopService`.

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::antseed_mcp as am;
use cloak_core::approval_contract::{
    APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage, ExecutionRevalidationInput,
    verify_approval_binding_for_execution,
};
use cloak_core::colony_e2e::ColonyPlan;
use cloak_core::colony_transport::{
    AntseedTryAskOutcome, fetch_buyer_deposit_status, try_ask_antseed_buyer,
};
use cloak_core::jcs::sha256_prefixed_jcs;
use cloak_core::memory_governor::{LeasePriority, Preemptibility, WorkLeaseKind};
use cloak_core::security_profile::SecurityProfile;
use cloak_core::storage::{ProcessJobObject, spawn_managed_child};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::domains::agent_home::{live_posture_from_meta, resolve_live_policy_for_mutation};
use crate::domains::antseed_colony::{ColonyRuntimeSnapshot, ColonyWorkerController};
use crate::service::{DesktopService, wire_to_profile};

const MAX_LOG_LINES: usize = 40;
const CLI_CMD_TIMEOUT_SECS: u64 = 15;

struct ManagedAntseedProcess {
    pid: u32,
    child: Child,
    job: Option<ProcessJobObject>,
    require_verifier: bool,
}

impl ManagedAntseedProcess {
    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn stop_gracefully(&mut self) {
        #[cfg(unix)]
        if self.pid > 1 && self.pid <= i32::MAX as u32 {
            unsafe {
                let _ = libc::kill(self.pid as libc::pid_t, libc::SIGTERM);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if !self.is_alive() {
                if let Some(ref j) = self.job {
                    j.disarm();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(ref j) = self.job {
            j.terminate_all();
        }
    }
}

struct ManagedSlot {
    proc: Option<ManagedAntseedProcess>,
    state: String,
}

impl ManagedSlot {
    fn new() -> Self {
        Self {
            proc: None,
            state: "off".into(),
        }
    }
    fn reap(&mut self) -> Option<bool> {
        let p = self.proc.as_mut()?;
        if p.is_alive() {
            return Some(p.require_verifier);
        }
        (self.proc, self.state) = (None, "off".into());
        None
    }
    fn stop(&mut self) {
        if let Some(mut old) = self.proc.take() {
            old.stop_gracefully();
        }
        self.state = "off".into();
    }
    fn start(
        &mut self,
        cli: &Path,
        args: &[&str],
        logs: Arc<Mutex<VecDeque<String>>>,
    ) -> Result<(), String> {
        self.stop();
        self.proc = Some(spawn_antseed_process(cli, args, logs)?);
        self.state = "on".into();
        Ok(())
    }
}

struct AntseedSupervisorInner {
    buyer: ManagedSlot,
    seller: ManagedSlot,
    last_error: Option<String>,
    logs: Arc<Mutex<VecDeque<String>>>,
}

impl AntseedSupervisorInner {
    fn start_buyer(&mut self, cli: &Path, require_verifier: bool) -> Result<(), String> {
        self.buyer.stop();
        let args: &[&str] = if require_verifier {
            if std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 8377)).is_err() {
                return Err(
                    "Port 8377 is unavailable. Stop any external buyer and try again.".into(),
                );
            }
            &["buyer", "start", "--require-verifier"]
        } else {
            &["buyer", "start"]
        };
        self.buyer.start(cli, args, Arc::clone(&self.logs))?;
        self.last_error = None;
        Ok(())
    }
}

pub(crate) struct AntseedRuntimeSlot {
    sup: Arc<Mutex<AntseedSupervisorInner>>,
    pub(crate) colony: ColonyWorkerController,
}

impl AntseedRuntimeSlot {
    pub(crate) fn new(data_dir: PathBuf) -> Self {
        Self {
            sup: Arc::new(Mutex::new(AntseedSupervisorInner {
                buyer: ManagedSlot::new(),
                seller: ManagedSlot::new(),
                last_error: None,
                logs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES))),
            })),
            colony: ColonyWorkerController::new(data_dir),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedRuntimeStatus {
    pub cli: am::AntseedCliDetection,
    pub verifier: am::AntseedVerifierStatus,
    pub buyer_state: String,
    pub buyer_owned: bool,
    pub buyer_require_verifier: bool,
    pub seller_state: String,
    pub seller_owned: bool,
    pub colony: ColonyRuntimeSnapshot,
    pub last_error: Option<String>,
    pub recent_logs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedVerifierRepairOutcome {
    pub status: am::AntseedVerifierStatus,
    pub buyer_restarted: bool,
    pub summary: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedDesktopWalletSnapshot {
    pub cli_ready: bool,
    pub wallet_address: Option<String>,
    pub usdc_balance: Option<String>,
    pub eth_gas_balance: Option<String>,
    pub deposit_summary: Option<String>,
    pub ants_summary: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedActionRequest {
    pub action: String,
    pub proposal_id: Option<String>,
    pub require_verifier: bool,
    pub amount_usdc: Option<String>,
    pub payout_wallet: Option<String>,
    pub destination: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntseedActionOutcome {
    pub action: String,
    pub summary: String,
    pub detail: Option<String>,
    pub payout_code: Option<String>,
}

fn cli_cmd(cli_path: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(cli_path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn pipe_logs(name: &str, reader: impl Read + Send + 'static, logs: Arc<Mutex<VecDeque<String>>>) {
    let _ = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                if !line.trim().is_empty() {
                    let mut g = logs.lock().unwrap_or_else(|e| e.into_inner());
                    if g.len() >= MAX_LOG_LINES {
                        g.pop_front();
                    }
                    g.push_back(line.chars().take(240).collect());
                }
            }
        });
}

fn spawn_antseed_process(
    cli_path: &Path,
    args: &[&str],
    logs: Arc<Mutex<VecDeque<String>>>,
) -> Result<ManagedAntseedProcess, String> {
    let mut child = spawn_managed_child(cli_cmd(cli_path, args))
        .map_err(|e| format!("Could not launch `{}`: {e}", cli_path.display()))?;
    let pid = child.id();
    let job = ProcessJobObject::attach_pid(pid).ok();
    if let Some(s) = child.stdout.take() {
        pipe_logs("antseed-stdout", s, Arc::clone(&logs));
    }
    if let Some(s) = child.stderr.take() {
        pipe_logs("antseed-stderr", s, logs);
    }
    Ok(ManagedAntseedProcess {
        pid,
        child,
        job,
        require_verifier: args.contains(&"--require-verifier"),
    })
}

fn run_antseed_cli_bounded(
    cli_path: &Path,
    args: &[&str],
    timeout_secs: u64,
) -> Result<String, String> {
    let mut child = spawn_managed_child(cli_cmd(cli_path, args))
        .map_err(|e| format!("Failed to invoke `{}`: {e}", cli_path.display()))?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let out = child
                    .wait_with_output()
                    .map_err(|e| format!("Failed reading CLI output: {e}"))?;
                let (stdout, stderr) = (
                    String::from_utf8_lossy(&out.stdout).trim().to_owned(),
                    String::from_utf8_lossy(&out.stderr).trim().to_owned(),
                );
                if out.status.success() {
                    return Ok(if stdout.is_empty() { stderr } else { stdout });
                }
                let detail = if !stderr.is_empty() { stderr } else { stdout };
                return Err(if detail.is_empty() {
                    format!("`antseed {}` exited with {}", args.join(" "), out.status)
                } else {
                    detail.chars().take(300).collect()
                });
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(60)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "`antseed {}` timed out after {timeout_secs}s.",
                    args.join(" ")
                ));
            }
        }
    }
}

fn home_dir_fallback(data_dir: &Path) -> PathBuf {
    cloak_core::storage::user_home_dir().unwrap_or_else(|| data_dir.to_path_buf())
}

fn json_str_any(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.get(*k)).map(|v| {
        v.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| v.to_string())
    })
}

impl DesktopService {
    fn antseed_slot(&self) -> (Arc<Mutex<AntseedSupervisorInner>>, ColonyWorkerController) {
        let g = self.lock_inner();
        (Arc::clone(&g.antseed.sup), g.antseed.colony.clone())
    }

    fn require_private_cloud_unlocked(&self, action: &str) -> Result<(PathBuf, u64), String> {
        let g = self.lock_inner();
        if g.meta.locked {
            return Err(format!("Unlock Cloak before {action}."));
        }
        if g.meta.offline_session_enforced {
            return Err(format!(
                "Offline Session is active. Disable Offline Session before {action}."
            ));
        }
        if wire_to_profile(&g.meta.security_profile) != SecurityProfile::PrivateCloud {
            return Err(format!("Choose Private Cloud in Settings before {action}."));
        }
        let dir = g.db_path.parent().map_or_else(
            || g.workspace_agent.workspace_root.clone(),
            Path::to_path_buf,
        );
        Ok((dir, g.meta.service_generation))
    }

    fn record_antseed_outcome(
        &self,
        dir: &Path,
        pid: Option<&str>,
        ok: bool,
        ev: &str,
        detail: &str,
    ) {
        if let Some(pid) = pid {
            let _ =
                am::mark_antseed_proposal_status(dir, pid, if ok { "approved" } else { "failed" });
        }
        let _ = self
            .lock_inner()
            .ledger
            .record_audit("antseed", 0, ev, detail);
        let _ = self.antseed_sync_runtime_health(false);
    }

    pub fn antseed_sync_runtime_health(&self, probe_host: bool) -> AntseedRuntimeStatus {
        let (sup, colony) = self.antseed_slot();
        let dir = self.data_dir();
        let home = home_dir_fallback(&dir);
        let cli = am::resolve_antseed_cli_and_node(&home);
        let verifier =
            am::inspect_antseed_verifier_drift(cli.cli_path.as_deref().map(Path::new), &home);
        let col = colony.snapshot(probe_host);
        let (buyer_state, bver, seller_state, seller_owned, last_error, recent_logs) = {
            let mut s = sup.lock().expect("antseed sup lock");
            let (bver, slive) = (s.buyer.reap(), s.seller.reap().is_some());
            let logs = s
                .logs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .cloned()
                .collect();
            (
                s.buyer.state.clone(),
                bver,
                s.seller.state.clone(),
                slive,
                s.last_error.clone(),
                logs,
            )
        };
        let dl = self
            .lock_inner()
            .readonly_host_snapshot
            .local_models
            .iter()
            .filter(|m| m.installed)
            .count() as u32;
        let yield_state = if col.phase == "sharing" || seller_state == "on" {
            "active"
        } else if col.phase == "paused" {
            "paused"
        } else {
            "inactive"
        };
        let health = am::AntseedOperationalHealthSnapshot {
            tool_installed: cli.cli_installed && cli.cli_meets_minimum,
            tool_version: cli.cli_version.clone(),
            native_colony_ready: self.platform_capabilities().os == "macos",
            buyer_state: buyer_state.clone(),
            seller_state: seller_state.clone(),
            colony_phase: col.phase.clone(),
            peer_count: None,
            available_model_ids: Vec::new(),
            local_model_count: u32::from(dl > 0),
            downloaded_cloak_model_count: dl,
            colony_memory_lease_bytes: col.memory_lease_bytes,
            host_on_battery: col.host_on_battery,
            host_high_thermal: col.host_high_thermal,
            colony_plan_ready: col.plan_ready,
            external_colony_running: col.external_colony_running,
            colony_free_limit_needed: col.free_limit_needed,
            serving_yield_state: yield_state.into(),
            active_device_reservation: col.memory_lease_id.is_some(),
            last_observed_at: Some(Utc::now().to_rfc3339()),
        };
        let _ = am::write_antseed_runtime_health(&dir, &health);
        AntseedRuntimeStatus {
            cli,
            verifier,
            buyer_state,
            buyer_owned: bver.is_some(),
            buyer_require_verifier: bver.unwrap_or(false),
            seller_state,
            seller_owned,
            colony: col,
            last_error,
            recent_logs,
        }
    }

    fn release_colony_lease_cb(&self) -> impl Fn(u64) + Send + Sync + 'static {
        let inner = Arc::downgrade(&self.inner);
        move |lid| {
            if let Some(arc) = inner.upgrade()
                && let Ok(g) = arc.lock()
            {
                let _ = g
                    .governor
                    .release_work_lease_with_token(WorkLeaseKind::Antseed, Some(lid));
            }
        }
    }

    pub fn antseed_enforce_policy_teardown(&self, reason: &str) {
        let (sup, colony) = self.antseed_slot();
        {
            let mut s = sup.lock().expect("antseed sup lock");
            s.buyer.stop();
            s.seller.stop();
        }
        let snap = colony.snapshot(false);
        if snap.memory_lease_id.is_some() || !matches!(snap.phase.as_str(), "idle" | "stopped") {
            let _ = colony.stop_and_confirm(
                &self.runtime_bridge().handle(),
                reason,
                snap.memory_lease_id,
                self.release_colony_lease_cb(),
            );
        }
        let _ = self.antseed_sync_runtime_health(false);
    }

    pub fn antseed_colony_import_join(&self, raw_text: &str) -> Result<ColonyPlan, String> {
        let plan = self.antseed_slot().1.import_join_text(raw_text)?;
        let _ = self.antseed_sync_runtime_health(false);
        Ok(plan)
    }

    pub fn antseed_colony_save_plan(&self, plan: ColonyPlan) -> Result<ColonyPlan, String> {
        let saved = self.antseed_slot().1.save_plan(plan)?;
        let _ = self.antseed_sync_runtime_health(false);
        Ok(saved)
    }

    fn authorize_antseed_effect(
        &self,
        op_id: &str,
        stage: ApprovalStage,
        dest: &str,
        reason: &str,
        currency: &str,
        args_val: &Value,
    ) -> Result<ApprovalBindingV3, String> {
        let (dir, exp_gen) = self.require_private_cloud_unlocked(reason)?;
        let now = Utc::now();
        let pre = resolve_live_policy_for_mutation(
            &dir,
            live_posture_from_meta(&self.lock_inner().meta),
            now,
        )?;
        let sha = sha256_prefixed_jcs(args_val).map_err(|e| format!("JCS hash error: {e}"))?;
        let binding = ApprovalBindingV3 {
            schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
            approval_id: Uuid::new_v4(),
            operation_kind: op_id.to_owned(),
            stage,
            destination: dest.to_owned(),
            artifact_or_args_sha256: sha.clone(),
            max_cost_micro_usd: 0,
            currency: currency.to_owned(),
            expires_at_rfc3339: (now + chrono::Duration::minutes(5)).to_rfc3339(),
            policy_epoch: pre.policy_epoch,
            posture_hash: pre.posture_hash.clone(),
            challenge_nonce: Uuid::new_v4().to_string(),
            approving_principal_id: self.owner_principal_id,
            approving_device_id: self.device_id.clone(),
        };
        let ev = self
            .request_owner_presence(reason, exp_gen)
            .map_err(|e| format!("Owner confirmation cancelled or failed: {e}"))?;
        let post_posture = {
            let mut g = self.lock_inner();
            if ev.simulated
                || g.meta.locked
                || g.meta.service_generation != exp_gen
                || !g.is_presence_authorized(self.owner_principal_id, &self.device_id, &ev, true)
            {
                return Err(
                    "Session or security posture changed during owner confirmation.".into(),
                );
            }
            live_posture_from_meta(&g.meta)
        };
        let live = resolve_live_policy_for_mutation(&dir, post_posture, Utc::now())?;
        verify_approval_binding_for_execution(
            &binding,
            &ExecutionRevalidationInput {
                live_policy: &live,
                expected_operation_kind: op_id,
                expected_stage: stage,
                expected_destination: dest,
                live_artifact_or_args_sha256: &sha,
                actual_cost_micro_usd: 0,
                expected_currency: currency,
                now: Utc::now(),
            },
        )
        .map_err(|e| format!("Approval revalidation blocked execution: {e}"))?;
        Ok(binding)
    }

    pub fn antseed_repair_verifier_authenticated(
        &self,
        pinned_version: &str,
        proposal_id: Option<&str>,
    ) -> Result<AntseedVerifierRepairOutcome, String> {
        let (pin, dir) = (pinned_version.trim(), self.data_dir());
        let home = home_dir_fallback(&dir);
        let binding = self.authorize_antseed_effect(
            "antseed.verifier_repair",
            ApprovalStage::Execute,
            &format!("npm:@antseed/antseed-verifier@{pin}"),
            &format!("Prepare pinned @antseed/antseed-verifier@{pin} with --ignore-scripts"),
            "USD",
            &json!({
                "package": "@antseed/antseed-verifier",
                "version": pin,
                "pluginsDir": home.join(".antseed/plugins").display().to_string(),
            }),
        )?;
        let status =
            am::repair_antseed_verifier_pinned(None, &home, pin, Duration::from_secs(120))?;
        let mut buyer_restarted = false;
        let cli = am::resolve_antseed_cli_and_node(&home);
        if let Some(p) = cli.cli_path.as_deref().map(Path::new) {
            let (sup, _) = self.antseed_slot();
            let mut s = sup.lock().expect("antseed sup lock");
            if s.buyer.reap().is_some() {
                match s.start_buyer(p, true) {
                    Ok(()) => buyer_restarted = true,
                    Err(e) => (s.buyer.state, s.last_error) = ("failed".into(), Some(e)),
                }
            }
        }
        self.record_antseed_outcome(
            &dir,
            proposal_id,
            true,
            "antseed_verifier_repaired",
            &format!(
                "Prepared @antseed/antseed-verifier@{pin} (approval {}, buyer_restarted={buyer_restarted}).",
                binding.approval_id
            ),
        );
        let summary = if buyer_restarted {
            format!(
                "Verified @antseed/antseed-verifier@{pin} and restarted owned Antseed buyer with --require-verifier."
            )
        } else {
            format!(
                "Verified @antseed/antseed-verifier@{pin} with owner approval. Start buyer with verification required."
            )
        };
        Ok(AntseedVerifierRepairOutcome {
            status,
            buyer_restarted,
            summary,
        })
    }

    pub fn antseed_try_ask(
        &self,
        model: &str,
        prompt: &str,
        require_verifier: bool,
    ) -> Result<AntseedTryAskOutcome, String> {
        let _ = self.require_private_cloud_unlocked("testing the local Antseed buyer")?;
        if require_verifier {
            match self
                .antseed_slot()
                .0
                .lock()
                .expect("antseed sup lock")
                .buyer
                .reap()
            {
                Some(true) => {}
                Some(false) => {
                    return Err("Restart the buyer with verification before asking.".into());
                }
                None => return Err("Start a managed buyer with verification before asking.".into()),
            }
        }
        Ok(self
            .runtime_bridge()
            .handle()
            .block_on(try_ask_antseed_buyer(
                model,
                prompt,
                Duration::from_secs(45),
            )))
    }

    pub fn antseed_read_desktop_wallet_status(&self) -> AntseedDesktopWalletSnapshot {
        let err_snap = |msg: String| AntseedDesktopWalletSnapshot {
            error: Some(msg),
            ..Default::default()
        };
        if self.lock_inner().meta.locked {
            return err_snap("Unlock Cloak to inspect Base wallet & ANTS status.".into());
        }
        let cli = am::resolve_antseed_cli_and_node(&home_dir_fallback(&self.data_dir()));
        let Some(cli_path) = cli.cli_path.as_deref().map(Path::new) else {
            return err_snap(cli.install_hint);
        };
        let mut snap = AntseedDesktopWalletSnapshot {
            cli_ready: cli.cli_meets_minimum && cli.node_meets_minimum,
            ..Default::default()
        };
        let cli_json = |args: &[&str]| {
            run_antseed_cli_bounded(cli_path, args, 8)
                .ok()
                .and_then(|o| serde_json::from_str::<Value>(&o).ok())
        };
        if let Some(v) = cli_json(&["buyer", "identity", "list", "--json"]) {
            snap.wallet_address = v
                .pointer("/0/address")
                .or_else(|| v.pointer("/identities/0/address"))
                .or_else(|| v.get("address"))
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if let Some(v) = cli_json(&["buyer", "balance", "--json"]) {
            snap.usdc_balance = json_str_any(&v, &["usdc", "usdcFormatted", "balance"]);
            snap.eth_gas_balance = json_str_any(&v, &["eth", "ethFormatted"]);
        }
        if let Some(dep) = self
            .runtime_bridge()
            .handle()
            .block_on(fetch_buyer_deposit_status(Duration::from_secs(3)))
        {
            let (avail, auth) = (
                json_str_any(&dep, &["available", "balance"]),
                dep.get("authorized").and_then(Value::as_bool),
            );
            snap.deposit_summary = Some(match (avail, auth) {
                (Some(a), Some(true)) => format!("Deposit {a} · Authorized"),
                (Some(a), Some(false)) => format!("Deposit {a} · Not authorized yet"),
                (Some(a), None) => format!("Deposit {a}"),
                (None, Some(true)) => "Buyer deposit authorized".into(),
                _ => "Deposit watcher reachable".into(),
            });
        }
        if let Ok(out) = run_antseed_cli_bounded(cli_path, &["ants", "status", "--json"], 8) {
            snap.ants_summary = serde_json::from_str::<Value>(&out)
                .ok()
                .map(|v| {
                    let s = json_str_any(&v, &["staked", "stakedFormatted"])
                        .unwrap_or_else(|| "0".into());
                    let c =
                        json_str_any(&v, &["claimable", "rewards"]).unwrap_or_else(|| "0".into());
                    format!("Staked: {s} ANTS · Claimable: {c}")
                })
                .or_else(|| Some(out.chars().take(120).collect()));
        }
        snap
    }

    pub fn antseed_execute_owner_action(
        &self,
        req: AntseedActionRequest,
    ) -> Result<AntseedActionOutcome, String> {
        let dir = self.data_dir();
        let home = home_dir_fallback(&dir);
        let act = req.action.as_str();
        let outcome = |summary: String| AntseedActionOutcome {
            action: act.into(),
            summary,
            ..Default::default()
        };
        let fast: Option<Result<String, String>> = match act {
            "buyer_stop" | "seller_stop" => {
                let (sup, _) = self.antseed_slot();
                let mut s = sup.lock().expect("antseed sup lock");
                let lbl = if act == "buyer_stop" {
                    s.buyer.stop();
                    "buyer"
                } else {
                    s.seller.stop();
                    "seller"
                };
                Some(Ok(format!("Stopped owned Antseed {lbl}.")))
            }
            "colony_stop" => {
                let ok = self.antseed_slot().1.stop_and_confirm(
                    &self.runtime_bridge().handle(),
                    "Stopped by owner.",
                    None,
                    self.release_colony_lease_cb(),
                );
                Some(Ok(if ok {
                    "Stopped Antseed Colony worker and released MemoryGovernor lease.".into()
                } else {
                    "Colony stop unconfirmed; memory lease retained until worker exits.".into()
                }))
            }
            "colony_pause" => Some(self.antseed_slot().1.pause().map(|_| {
                if let Some(ref pid) = req.proposal_id {
                    let _ = am::mark_antseed_proposal_status(&dir, pid, "approved");
                }
                "Paused Antseed Colony serving.".into()
            })),
            _ => None,
        };
        if let Some(res) = fast {
            let msg = res?;
            let _ = self.antseed_sync_runtime_health(false);
            return Ok(outcome(msg));
        }

        let stage = match act {
            "buyer_withdraw" | "stake" | "extend" | "max_lock" | "claim_rewards" | "withdraw"
            | "authorize_self" | "colony_link_payout" => ApprovalStage::ClaimOrFund,
            _ => ApprovalStage::Execute,
        };
        let binding = self.authorize_antseed_effect(
            &format!("antseed.{act}"),
            stage,
            req.destination.as_deref().unwrap_or("antseed://base/8453"),
            &format!("Confirm Antseed action: {act}"),
            "USDC",
            &json!({
                "action": act,
                "requireVerifier": req.require_verifier,
                "amountUsdc": req.amount_usdc,
                "payoutWallet": req.payout_wallet,
            }),
        )?;

        let require_cli = |check_ver: bool| -> Result<PathBuf, String> {
            let cli = am::resolve_antseed_cli_and_node(&home);
            let p = cli
                .cli_path
                .as_deref()
                .map(PathBuf::from)
                .ok_or_else(|| cli.install_hint.clone())?;
            if check_ver && (!cli.node_meets_minimum || !cli.cli_meets_minimum) {
                return Err(cli.install_hint);
            }
            Ok(p)
        };
        const CLI_ACTIONS: &[(&str, [&str; 2])] = &[
            ("authorize_self", ["buyer", "authorize"]),
            ("buyer_withdraw", ["buyer", "withdraw"]),
            ("seller_register", ["seller", "register"]),
            ("stake", ["ants", "stake"]),
            ("extend", ["ants", "extend"]),
            ("max_lock", ["ants", "max-lock"]),
            ("claim_rewards", ["ants", "claim"]),
            ("withdraw", ["ants", "withdraw"]),
        ];

        let result: Result<AntseedActionOutcome, String> = (|| match act {
            "buyer_start" => {
                let p = require_cli(true)?;
                if req.require_verifier {
                    let v = am::inspect_antseed_verifier_drift(Some(&p), &home);
                    if v.status != "aligned" {
                        return Err(v.detail.unwrap_or_else(|| {
                            "Prepare the pinned @antseed/antseed-verifier before starting with --require-verifier.".into()
                        }));
                    }
                }
                self.antseed_slot()
                    .0
                    .lock()
                    .expect("antseed sup lock")
                    .start_buyer(&p, req.require_verifier)?;
                Ok(outcome(if req.require_verifier {
                    "Started Antseed buyer with --require-verifier on 127.0.0.1:8377.".into()
                } else {
                    "Started Antseed buyer on 127.0.0.1:8377.".into()
                }))
            }
            "seller_start" => {
                let p = require_cli(true)?;
                let (sup, _) = self.antseed_slot();
                let mut s = sup.lock().expect("antseed sup lock");
                let logs = Arc::clone(&s.logs);
                s.seller.start(&p, &["seller", "start"], logs)?;
                s.last_error = None;
                Ok(outcome("Started Antseed direct P2P seller.".into()))
            }
            "colony_start_paid" | "colony_start" => {
                let inner = Arc::clone(&self.inner);
                let snap = self.antseed_slot().1.start(
                    &self.runtime_bridge().handle(),
                    self.platform_capabilities().os,
                    None,
                    move |bytes| {
                        inner
                            .lock()
                            .expect("service lock")
                            .governor
                            .try_acquire_work_lease(
                                WorkLeaseKind::Antseed,
                                LeasePriority::BackgroundWork,
                                Preemptibility::Checkpointable,
                                bytes,
                                Instant::now(),
                            )
                            .map(|p| p.lease_id)
                            .map_err(|d| {
                                format!("MemoryGovernor denied Colony serving lease: {}", d.reason)
                            })
                    },
                    self.release_colony_lease_cb(),
                )?;
                Ok(outcome(format!(
                    "Started built-in Colony worker ({}) with MemoryGovernor work lease.",
                    snap.plan.service
                )))
            }
            "colony_resume" => {
                let snap = self.antseed_slot().1.resume()?;
                Ok(outcome(format!(
                    "Resumed built-in Colony worker ({}).",
                    snap.plan.service
                )))
            }
            "colony_link_payout" => {
                let w = req
                    .payout_wallet
                    .as_deref()
                    .filter(|w| !w.trim().is_empty())
                    .ok_or("Enter a valid 0x Base payout wallet address first.")?;
                let code = self
                    .antseed_slot()
                    .1
                    .sign_payout_link_code(&self.runtime_bridge().handle(), w)?;
                Ok(AntseedActionOutcome {
                    action: act.into(),
                    summary: "Signed antseed-link payout code for verified pool contract.".into(),
                    detail: Some(format!("Payout wallet {w}")),
                    payout_code: Some(code),
                })
            }
            _ => {
                let (_, base) = CLI_ACTIONS
                    .iter()
                    .find(|(k, _)| *k == act)
                    .ok_or_else(|| format!("Unsupported Antseed execution action: {act}"))?;
                let p = require_cli(false)?;
                let mut refs: Vec<&str> = base.to_vec();
                if let Some(amt) = req
                    .amount_usdc
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !amt.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                        return Err("Amount must be a plain decimal number.".into());
                    }
                    refs.extend(["--amount", amt]);
                }
                let out = run_antseed_cli_bounded(&p, &refs, CLI_CMD_TIMEOUT_SECS)?;
                Ok(AntseedActionOutcome {
                    action: act.into(),
                    summary: format!("Executed `antseed {}` with owner approval.", refs.join(" ")),
                    detail: (!out.is_empty()).then_some(out),
                    payout_code: None,
                })
            }
        })();

        let st = if result.is_ok() { "ok" } else { "err" };
        self.record_antseed_outcome(
            &dir,
            req.proposal_id.as_deref(),
            result.is_ok(),
            "antseed_owner_action",
            &format!("Antseed {act} ({st}, approval {}).", binding.approval_id),
        );
        result
    }
}
