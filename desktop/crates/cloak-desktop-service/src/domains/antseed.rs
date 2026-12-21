//! Cross-platform Antseed Buyer/Seller process supervisor, live `runtime-health.json` writer,
//! OS-owner-presence + `ApprovalBindingV3` verifier repair & wallet/ANTS execution, Try/Ask,
//! and native pure-Rust Colony lifecycle coordination for `DesktopService`.

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use cloak_core::antseed_mcp::{
    AntseedCliDetection, AntseedOperationalHealthSnapshot, AntseedVerifierStatus,
    inspect_antseed_verifier_drift, mark_antseed_proposal_status, record_work_provider_activity,
    repair_antseed_verifier_pinned, resolve_antseed_cli_and_node, write_antseed_runtime_health,
};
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
                if let Some(ref job) = self.job {
                    job.disarm();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(ref job) = self.job {
            job.terminate_all();
        }
    }
}

struct AntseedSupervisorInner {
    buyer: Option<ManagedAntseedProcess>,
    seller: Option<ManagedAntseedProcess>,
    buyer_state: String,
    seller_state: String,
    last_error: Option<String>,
    logs: Arc<Mutex<VecDeque<String>>>,
}

impl AntseedSupervisorInner {
    fn live_buyer_verification(&mut self) -> Option<bool> {
        let buyer = self.buyer.as_mut()?;
        if buyer.is_alive() {
            return Some(buyer.require_verifier);
        }
        self.buyer = None;
        self.buyer_state = "off".into();
        None
    }

    fn start_buyer(&mut self, cli: &Path, require_verifier: bool) -> Result<(), String> {
        if let Some(mut old) = self.buyer.take() {
            old.stop_gracefully();
        }
        self.buyer_state = "off".into();
        let args: &[&str] = if require_verifier {
            // A child can still be alive while it fails to bind an external buyer's port.
            if std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 8377)).is_err() {
                return Err(
                    "Port 8377 is unavailable. Stop any external buyer and try again.".into(),
                );
            }
            &["buyer", "start", "--require-verifier"]
        } else {
            &["buyer", "start"]
        };
        self.buyer = Some(spawn_antseed_process(cli, args, Arc::clone(&self.logs))?);
        self.buyer_state = "on".into();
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
                buyer: None,
                seller: None,
                buyer_state: "off".into(),
                seller_state: "off".into(),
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
    pub cli: AntseedCliDetection,
    pub verifier: AntseedVerifierStatus,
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
    pub status: AntseedVerifierStatus,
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

fn push_log(logs: &Arc<Mutex<VecDeque<String>>>, line: String) {
    let mut g = logs.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= MAX_LOG_LINES {
        g.pop_front();
    }
    g.push_back(line);
}

fn spawn_antseed_process(
    cli_path: &Path,
    args: &[&str],
    logs: Arc<Mutex<VecDeque<String>>>,
) -> Result<ManagedAntseedProcess, String> {
    let mut cmd = Command::new(cli_path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_managed_child(cmd)
        .map_err(|e| format!("Could not launch `{}`: {e}", cli_path.display()))?;
    let pid = child.id();
    let job = ProcessJobObject::attach_pid(pid).ok();
    if let Some(stdout) = child.stdout.take() {
        let l = Arc::clone(&logs);
        let _ = std::thread::Builder::new()
            .name("antseed-stdout".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if !line.trim().is_empty() {
                        push_log(&l, line.chars().take(240).collect());
                    }
                }
            });
    }
    if let Some(stderr) = child.stderr.take() {
        let l = Arc::clone(&logs);
        let _ = std::thread::Builder::new()
            .name("antseed-stderr".into())
            .spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    if !line.trim().is_empty() {
                        push_log(&l, line.chars().take(240).collect());
                    }
                }
            });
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
    let mut cmd = Command::new(cli_path);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = spawn_managed_child(cmd)
        .map_err(|e| format!("Failed to invoke `{}`: {e}", cli_path.display()))?;
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                let out = child
                    .wait_with_output()
                    .map_err(|e| format!("Failed reading CLI output: {e}"))?;
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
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
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(60));
            }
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

struct AntseedEffectSpec<'a> {
    op_id: &'a str,
    stage: ApprovalStage,
    destination: &'a str,
    reason: &'a str,
    max_cost_micro_usd: u64,
    currency: &'a str,
}

fn home_dir_fallback(data_dir: &Path) -> PathBuf {
    cloak_core::storage::user_home_dir().unwrap_or_else(|| data_dir.to_path_buf())
}

impl DesktopService {
    fn antseed_slot(&self) -> (Arc<Mutex<AntseedSupervisorInner>>, ColonyWorkerController) {
        let g = self.inner.lock().expect("service lock");
        (Arc::clone(&g.antseed.sup), g.antseed.colony.clone())
    }

    fn require_private_cloud_unlocked(&self, action_label: &str) -> Result<(PathBuf, u64), String> {
        let g = self.inner.lock().expect("service lock");
        if g.meta.locked {
            return Err(format!("Unlock Cloak before {action_label}."));
        }
        if g.meta.offline_session_enforced {
            return Err(format!(
                "Offline Session is active. Disable Offline Session before {action_label}."
            ));
        }
        let prof = wire_to_profile(&g.meta.security_profile);
        if prof != SecurityProfile::PrivateCloud {
            return Err(format!(
                "Choose Private Cloud in Settings before {action_label}."
            ));
        }
        let dir = g
            .db_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| g.workspace_agent.workspace_root.clone());
        Ok((dir, g.meta.service_generation))
    }

    /// Reaps any exited owned children and synchronizes `<data_dir>/antseed/runtime-health.json`.
    pub fn antseed_sync_runtime_health(&self, probe_host: bool) -> AntseedRuntimeStatus {
        let (sup, colony) = self.antseed_slot();
        let data_dir = self.data_dir();
        let home = home_dir_fallback(&data_dir);
        let cli = resolve_antseed_cli_and_node(&home);
        let verifier =
            inspect_antseed_verifier_drift(cli.cli_path.as_deref().map(Path::new), &home);
        let col_snap = colony.snapshot(probe_host);

        let (buyer_state, buyer_owned, buyer_req_v, seller_state, seller_owned, last_error, logs) = {
            let mut s = sup.lock().expect("antseed sup lock");
            let buyer_verification = s.live_buyer_verification();
            if let Some(proc) = s.seller.as_mut()
                && !proc.is_alive()
            {
                s.seller = None;
                s.seller_state = "off".into();
            }
            let recent: Vec<String> = s
                .logs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .cloned()
                .collect();
            (
                s.buyer_state.clone(),
                buyer_verification.is_some(),
                buyer_verification.unwrap_or(false),
                s.seller_state.clone(),
                s.seller.is_some(),
                s.last_error.clone(),
                recent,
            )
        };

        let (local_models_count, downloaded_count) = {
            let g = self.inner.lock().expect("service lock");
            let lm = &g.readonly_host_snapshot.local_models;
            let installed = lm.iter().filter(|m| m.installed).count() as u32;
            let running =
                u32::from(!col_snap.plan.local_base_url.trim().is_empty() && installed > 0);
            (running.max(u32::from(installed > 0)), installed)
        };

        let yield_state = if col_snap.phase == "sharing" || seller_state == "on" {
            "active"
        } else if col_snap.phase == "paused" {
            "paused"
        } else {
            "inactive"
        };

        let health = AntseedOperationalHealthSnapshot {
            tool_installed: cli.cli_installed && cli.cli_meets_minimum,
            tool_version: cli.cli_version.clone(),
            native_colony_ready: self.platform_capabilities().os == "macos",
            buyer_state: buyer_state.clone(),
            seller_state: seller_state.clone(),
            colony_phase: col_snap.phase.clone(),
            peer_count: None,
            available_model_ids: Vec::new(),
            local_model_count: local_models_count,
            downloaded_cloak_model_count: downloaded_count,
            colony_memory_lease_bytes: col_snap.memory_lease_bytes,
            host_on_battery: col_snap.host_on_battery,
            host_high_thermal: col_snap.host_high_thermal,
            colony_plan_ready: col_snap.plan_ready,
            external_colony_running: col_snap.external_colony_running,
            colony_free_limit_needed: col_snap.free_limit_needed,
            serving_yield_state: yield_state.into(),
            active_device_reservation: col_snap.memory_lease_id.is_some(),
            last_observed_at: Some(Utc::now().to_rfc3339()),
        };
        let _ = write_antseed_runtime_health(&data_dir, &health);

        AntseedRuntimeStatus {
            cli,
            verifier,
            buyer_state,
            buyer_owned,
            buyer_require_verifier: buyer_req_v,
            seller_state,
            seller_owned,
            colony: col_snap,
            last_error,
            recent_logs: logs,
        }
    }

    /// Unconditional teardown called on `LocalOnly`, `AnonCloud`, `OfflineSession`, lock, sleep,
    /// or exit. Stops owned buyer/seller and drain-stops Colony before releasing its memory lease.
    pub fn antseed_enforce_policy_teardown(&self, reason: &str) {
        let (sup, colony) = self.antseed_slot();
        {
            let mut s = sup.lock().expect("antseed sup lock");
            if let Some(mut b) = s.buyer.take() {
                b.stop_gracefully();
            }
            if let Some(mut sel) = s.seller.take() {
                sel.stop_gracefully();
            }
            s.buyer_state = "off".into();
            s.seller_state = "off".into();
        }
        let rt = self.runtime_bridge().handle();
        let snap = colony.snapshot(false);
        if snap.memory_lease_id.is_some() || !matches!(snap.phase.as_str(), "idle" | "stopped") {
            let inner = Arc::clone(&self.inner);
            let _ = colony.stop_and_confirm(&rt, reason, snap.memory_lease_id, move |lid| {
                if let Ok(g) = inner.lock() {
                    let _ = g
                        .governor
                        .release_work_lease_with_token(WorkLeaseKind::Antseed, Some(lid));
                }
            });
        }
        let _ = self.antseed_sync_runtime_health(false);
    }

    /// Preempts an active Colony background lease when foreground local AI needs unified memory.
    /// Returns `true` ONLY when Colony confirmed drain-stop and released the matching lease token.
    pub fn antseed_preempt_colony_for_foreground(&self, expected_lease_id: u64) -> bool {
        let (_, colony) = self.antseed_slot();
        let rt = self.runtime_bridge().handle();
        let inner = Arc::clone(&self.inner);
        let ok = colony.stop_and_confirm(
            &rt,
            "Paused Colony serving so foreground local AI can use unified memory.",
            Some(expected_lease_id),
            move |lid| {
                if let Ok(g) = inner.lock() {
                    let _ = g
                        .governor
                        .release_work_lease_with_token(WorkLeaseKind::Antseed, Some(lid));
                }
            },
        );
        let _ = self.antseed_sync_runtime_health(false);
        ok
    }

    /// Imports a Colony Join `.command` file or pasted CLI flags (pure-data, never executes shell).
    pub fn antseed_colony_import_join(&self, raw_text: &str) -> Result<ColonyPlan, String> {
        let (_, colony) = self.antseed_slot();
        let plan = colony.import_join_text(raw_text)?;
        let _ = self.antseed_sync_runtime_health(false);
        Ok(plan)
    }

    /// Saves updated Colony plan fields (pool, service, pin, local model, free/hr) cleanly.
    pub fn antseed_colony_save_plan(&self, plan: ColonyPlan) -> Result<ColonyPlan, String> {
        let (_, colony) = self.antseed_slot();
        let saved = colony.save_plan(plan)?;
        let _ = self.antseed_sync_runtime_health(false);
        Ok(saved)
    }

    /// Authorizes an exact-effect Antseed action via OS owner presence (`Touch ID` / `Windows Hello`
    /// / `Polkit`) and revalidates `ApprovalBindingV3` immediately before execution.
    fn authorize_antseed_effect(
        &self,
        spec: &AntseedEffectSpec<'_>,
        args_val: &Value,
    ) -> Result<ApprovalBindingV3, String> {
        let (data_dir, expected_gen) = self.require_private_cloud_unlocked(spec.reason)?;
        let now = Utc::now();
        let pre_posture = {
            let g = self.inner.lock().expect("service lock");
            live_posture_from_meta(&g.meta)
        };
        let pre_policy = resolve_live_policy_for_mutation(&data_dir, pre_posture, now)?;
        let args_sha = sha256_prefixed_jcs(args_val).map_err(|e| format!("JCS hash error: {e}"))?;
        let nonce = Uuid::new_v4().to_string();
        let binding = ApprovalBindingV3 {
            schema_version: APPROVAL_BINDING_SCHEMA_VERSION,
            approval_id: Uuid::new_v4(),
            operation_kind: spec.op_id.to_owned(),
            stage: spec.stage,
            destination: spec.destination.to_owned(),
            artifact_or_args_sha256: args_sha.clone(),
            max_cost_micro_usd: spec.max_cost_micro_usd,
            currency: spec.currency.to_owned(),
            expires_at_rfc3339: (now + chrono::Duration::minutes(5)).to_rfc3339(),
            policy_epoch: pre_policy.policy_epoch,
            posture_hash: pre_policy.posture_hash.clone(),
            challenge_nonce: nonce,
            approving_principal_id: self.owner_principal_id,
            approving_device_id: self.device_id.clone(),
        };

        let evidence = self
            .request_owner_presence(spec.reason, expected_gen)
            .map_err(|e| format!("Owner confirmation cancelled or failed: {e}"))?;

        let post_posture = {
            let mut g = self.inner.lock().expect("service lock");
            let consumed = g.pending_presence_nonces.remove(&evidence.nonce);
            if !consumed
                || g.meta.locked
                || g.meta.service_generation != expected_gen
                || !evidence.is_authorized_for(
                    self.owner_principal_id,
                    &self.device_id,
                    g.meta.service_generation,
                    g.presence_lock_epoch,
                    g.fixture_mode,
                )
            {
                return Err(
                    "Session or security posture changed during owner confirmation.".into(),
                );
            }
            live_posture_from_meta(&g.meta)
        };
        let live_policy = resolve_live_policy_for_mutation(&data_dir, post_posture, Utc::now())?;
        verify_approval_binding_for_execution(
            &binding,
            &ExecutionRevalidationInput {
                live_policy: &live_policy,
                expected_operation_kind: spec.op_id,
                expected_stage: spec.stage,
                expected_destination: spec.destination,
                live_artifact_or_args_sha256: &args_sha,
                actual_cost_micro_usd: spec.max_cost_micro_usd,
                expected_currency: spec.currency,
                now: Utc::now(),
            },
        )
        .map_err(|e| format!("Approval revalidation blocked execution: {e}"))?;
        Ok(binding)
    }

    /// P1: OS-owner-presence + `ApprovalBindingV3`-verified pinned verifier repair, with
    /// automatic stop & restart of an owned Antseed buyer using `--require-verifier`.
    pub fn antseed_repair_verifier_authenticated(
        &self,
        pinned_version: &str,
        proposal_id: Option<&str>,
    ) -> Result<AntseedVerifierRepairOutcome, String> {
        let pin = pinned_version.trim();
        let data_dir = self.data_dir();
        let home = home_dir_fallback(&data_dir);
        let dest = format!("npm:@antseed/antseed-verifier@{pin}");
        let args_val = json!({
            "package": "@antseed/antseed-verifier",
            "version": pin,
            "pluginsDir": home.join(".antseed").join("plugins").display().to_string(),
        });
        let reason =
            format!("Prepare pinned @antseed/antseed-verifier@{pin} with --ignore-scripts");
        let binding = self.authorize_antseed_effect(
            &AntseedEffectSpec {
                op_id: "antseed.verifier_repair",
                stage: ApprovalStage::Execute,
                destination: &dest,
                reason: &reason,
                max_cost_micro_usd: 0,
                currency: "USD",
            },
            &args_val,
        )?;

        let status = repair_antseed_verifier_pinned(None, &home, pin, Duration::from_secs(120))?;

        let (sup, _) = self.antseed_slot();
        let mut buyer_restarted = false;
        let cli = resolve_antseed_cli_and_node(&home);
        if let Some(cli_path) = cli.cli_path.as_deref().map(Path::new) {
            let mut s = sup.lock().expect("antseed sup lock");
            if s.live_buyer_verification().is_some() {
                match s.start_buyer(cli_path, true) {
                    Ok(()) => buyer_restarted = true,
                    Err(e) => {
                        s.buyer_state = "failed".into();
                        s.last_error = Some(e);
                    }
                }
            }
        }

        if let Some(pid) = proposal_id {
            let _ = mark_antseed_proposal_status(&data_dir, pid, "approved");
        }
        {
            let mut g = self.inner.lock().expect("service lock");
            let _ = g.ledger.record_audit(
                "antseed",
                0,
                "antseed_verifier_repaired",
                &format!(
                    "Prepared @antseed/antseed-verifier@{pin} (approval {}, buyer_restarted={buyer_restarted}).",
                    binding.approval_id
                ),
            );
        }
        let _ = self.antseed_sync_runtime_health(false);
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

    /// P1: Inline Try / Ask against `127.0.0.1:8377/v1/chat/completions` via strict loopback.
    pub fn antseed_try_ask(
        &self,
        model: &str,
        prompt: &str,
        require_verifier: bool,
    ) -> Result<AntseedTryAskOutcome, String> {
        let _ = self.require_private_cloud_unlocked("testing the local Antseed buyer")?;
        let rt = self.runtime_bridge().handle();
        if require_verifier {
            let (sup, _) = self.antseed_slot();
            let mut s = sup.lock().expect("antseed sup lock");
            match s.live_buyer_verification() {
                Some(true) => {}
                Some(false) => {
                    return Err("Restart the buyer with verification before asking.".into());
                }
                None => return Err("Start a managed buyer with verification before asking.".into()),
            }
        }
        Ok(rt.block_on(try_ask_antseed_buyer(
            model,
            prompt,
            Duration::from_secs(45),
        )))
    }

    /// P1: Strictly Plane-B desktop-only read of Base wallet identity, USDC balance, deposit
    /// status, and ANTS status (blocked when locked, never exposed to Plane-A MCP agents).
    pub fn antseed_read_desktop_wallet_status(&self) -> AntseedDesktopWalletSnapshot {
        let locked = self.inner.lock().expect("service lock").meta.locked;
        if locked {
            return AntseedDesktopWalletSnapshot {
                error: Some("Unlock Cloak to inspect Base wallet & ANTS status.".into()),
                ..Default::default()
            };
        }
        let data_dir = self.data_dir();
        let home = home_dir_fallback(&data_dir);
        let cli = resolve_antseed_cli_and_node(&home);
        let Some(cli_path) = cli.cli_path.as_deref().map(Path::new) else {
            return AntseedDesktopWalletSnapshot {
                cli_ready: false,
                error: Some(cli.install_hint),
                ..Default::default()
            };
        };
        let mut snap = AntseedDesktopWalletSnapshot {
            cli_ready: cli.cli_meets_minimum && cli.node_meets_minimum,
            ..Default::default()
        };
        if let Ok(out) =
            run_antseed_cli_bounded(cli_path, &["buyer", "identity", "list", "--json"], 8)
            && let Ok(val) = serde_json::from_str::<Value>(&out)
        {
            snap.wallet_address = val
                .pointer("/0/address")
                .or_else(|| val.pointer("/identities/0/address"))
                .or_else(|| val.get("address"))
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
        if let Ok(out) = run_antseed_cli_bounded(cli_path, &["buyer", "balance", "--json"], 8)
            && let Ok(val) = serde_json::from_str::<Value>(&out)
        {
            snap.usdc_balance = val
                .get("usdc")
                .or_else(|| val.get("usdcFormatted"))
                .or_else(|| val.get("balance"))
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| Some(v.to_string()))
                });
            snap.eth_gas_balance =
                val.get("eth")
                    .or_else(|| val.get("ethFormatted"))
                    .and_then(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .or_else(|| Some(v.to_string()))
                    });
        }
        let rt = self.runtime_bridge().handle();
        if let Some(dep) = rt.block_on(fetch_buyer_deposit_status(Duration::from_secs(3))) {
            let avail = dep
                .get("available")
                .or_else(|| dep.get("balance"))
                .and_then(|v| {
                    v.as_str()
                        .map(str::to_owned)
                        .or_else(|| Some(v.to_string()))
                });
            let auth = dep.get("authorized").and_then(Value::as_bool);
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
                    let staked = v
                        .get("staked")
                        .or_else(|| v.get("stakedFormatted"))
                        .and_then(Value::as_str)
                        .unwrap_or("0");
                    let claimable = v
                        .get("claimable")
                        .or_else(|| v.get("rewards"))
                        .and_then(Value::as_str)
                        .unwrap_or("0");
                    format!("Staked: {staked} ANTS · Claimable: {claimable}")
                })
                .or_else(|| Some(out.chars().take(120).collect()));
        }
        snap
    }

    /// P0/P1: Executes an owner-approved Antseed Buyer, Seller, Colony, or Wallet/ANTS action
    /// gated behind OS owner presence + `ApprovalBindingV3` execution-time revalidation.
    pub fn antseed_execute_owner_action(
        &self,
        req: AntseedActionRequest,
    ) -> Result<AntseedActionOutcome, String> {
        let data_dir = self.data_dir();
        let home = home_dir_fallback(&data_dir);
        let act = req.action.as_str();
        let dest = req
            .destination
            .clone()
            .unwrap_or_else(|| "antseed://base/8453".into());
        let stage = match act {
            "buyer_withdraw" | "stake" | "extend" | "max_lock" | "claim_rewards" | "withdraw"
            | "authorize_self" | "colony_link_payout" => ApprovalStage::ClaimOrFund,
            _ => ApprovalStage::Execute,
        };
        let reason = format!("Confirm Antseed action: {act}");
        let args_val = json!({
            "action": act,
            "requireVerifier": req.require_verifier,
            "amountUsdc": req.amount_usdc,
            "payoutWallet": req.payout_wallet,
        });

        // Stopping or pausing is always permitted cleanly without blocking on posture.
        if act == "buyer_stop" {
            let (sup, _) = self.antseed_slot();
            let mut s = sup.lock().expect("antseed sup lock");
            if let Some(mut b) = s.buyer.take() {
                b.stop_gracefully();
            }
            s.buyer_state = "off".into();
            drop(s);
            let _ = self.antseed_sync_runtime_health(false);
            return Ok(AntseedActionOutcome {
                action: act.into(),
                summary: "Stopped owned Antseed buyer.".into(),
                ..Default::default()
            });
        }
        if act == "seller_stop" {
            let (sup, _) = self.antseed_slot();
            let mut s = sup.lock().expect("antseed sup lock");
            if let Some(mut sel) = s.seller.take() {
                sel.stop_gracefully();
            }
            s.seller_state = "off".into();
            drop(s);
            let _ = self.antseed_sync_runtime_health(false);
            return Ok(AntseedActionOutcome {
                action: act.into(),
                summary: "Stopped owned Antseed seller.".into(),
                ..Default::default()
            });
        }
        if act == "colony_stop" {
            let (_, colony) = self.antseed_slot();
            let rt = self.runtime_bridge().handle();
            let inner = Arc::clone(&self.inner);
            let ok = colony.stop_and_confirm(&rt, "Stopped by owner.", None, move |lid| {
                if let Ok(g) = inner.lock() {
                    let _ = g
                        .governor
                        .release_work_lease_with_token(WorkLeaseKind::Antseed, Some(lid));
                }
            });
            let _ = self.antseed_sync_runtime_health(false);
            return Ok(AntseedActionOutcome {
                action: act.into(),
                summary: if ok {
                    "Stopped Antseed Colony worker and released MemoryGovernor lease.".into()
                } else {
                    "Colony stop unconfirmed; memory lease retained until worker exits.".into()
                },
                ..Default::default()
            });
        }
        if act == "colony_pause" {
            let (_, colony) = self.antseed_slot();
            let _ = colony.pause()?;
            if let Some(ref pid) = req.proposal_id {
                let _ = mark_antseed_proposal_status(&data_dir, pid, "approved");
            }
            let _ = self.antseed_sync_runtime_health(false);
            return Ok(AntseedActionOutcome {
                action: act.into(),
                summary: "Paused Antseed Colony serving.".into(),
                ..Default::default()
            });
        }

        // All start, signing, and value-moving actions require OS owner presence + ApprovalBindingV3.
        let op_id = format!("antseed.{act}");
        let binding = self.authorize_antseed_effect(
            &AntseedEffectSpec {
                op_id: &op_id,
                stage,
                destination: &dest,
                reason: &reason,
                max_cost_micro_usd: 0,
                currency: "USDC",
            },
            &args_val,
        )?;

        let result: Result<AntseedActionOutcome, String> = match act {
            "buyer_start" => (|| {
                let cli = resolve_antseed_cli_and_node(&home);
                let cli_path = cli
                    .cli_path
                    .as_deref()
                    .map(Path::new)
                    .ok_or_else(|| cli.install_hint.clone())?;
                if !cli.node_meets_minimum || !cli.cli_meets_minimum {
                    return Err(cli.install_hint);
                }
                if req.require_verifier {
                    let ver = inspect_antseed_verifier_drift(Some(cli_path), &home);
                    if ver.status != "aligned" {
                        return Err(ver.detail.unwrap_or_else(|| {
                            "Prepare the pinned @antseed/antseed-verifier before starting with --require-verifier.".into()
                        }));
                    }
                }
                let (sup, _) = self.antseed_slot();
                let mut s = sup.lock().expect("antseed sup lock");
                s.start_buyer(cli_path, req.require_verifier)?;
                Ok(AntseedActionOutcome {
                    action: act.into(),
                    summary: if req.require_verifier {
                        "Started Antseed buyer with --require-verifier on 127.0.0.1:8377.".into()
                    } else {
                        "Started Antseed buyer on 127.0.0.1:8377.".into()
                    },
                    ..Default::default()
                })
            })(),
            "seller_start" => (|| {
                let cli = resolve_antseed_cli_and_node(&home);
                let cli_path = cli
                    .cli_path
                    .as_deref()
                    .map(Path::new)
                    .ok_or_else(|| cli.install_hint.clone())?;
                if !cli.node_meets_minimum || !cli.cli_meets_minimum {
                    return Err(cli.install_hint);
                }
                let (sup, _) = self.antseed_slot();
                let mut s = sup.lock().expect("antseed sup lock");
                if let Some(mut old) = s.seller.take() {
                    old.stop_gracefully();
                }
                let logs = Arc::clone(&s.logs);
                let proc = spawn_antseed_process(cli_path, &["seller", "start"], logs)?;
                s.seller = Some(proc);
                s.seller_state = "on".into();
                s.last_error = None;
                Ok(AntseedActionOutcome {
                    action: act.into(),
                    summary: "Started Antseed direct P2P seller.".into(),
                    ..Default::default()
                })
            })(),
            "colony_start_paid" | "colony_start" => (|| {
                let (_, colony) = self.antseed_slot();
                let rt = self.runtime_bridge().handle();
                let os = self.platform_capabilities().os;
                let inner_acq = Arc::clone(&self.inner);
                let inner_rel = Arc::downgrade(&self.inner);
                let snap = colony.start(
                    &rt,
                    os,
                    None,
                    move |bytes| {
                        let g = inner_acq.lock().expect("service lock");
                        g.governor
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
                    move |lid| {
                        if let Some(arc) = inner_rel.upgrade()
                            && let Ok(g) = arc.lock()
                        {
                            let _ = g
                                .governor
                                .release_work_lease_with_token(WorkLeaseKind::Antseed, Some(lid));
                        }
                    },
                )?;
                Ok(AntseedActionOutcome {
                    action: act.into(),
                    summary: format!(
                        "Started built-in Colony worker ({}) with MemoryGovernor work lease.",
                        snap.plan.service
                    ),
                    ..Default::default()
                })
            })(),
            "colony_resume" => (|| {
                let (_, colony) = self.antseed_slot();
                let snap = colony.resume()?;
                Ok(AntseedActionOutcome {
                    action: act.into(),
                    summary: format!("Resumed built-in Colony worker ({}).", snap.plan.service),
                    ..Default::default()
                })
            })(),
            "colony_link_payout" => (|| {
                let wallet = req
                    .payout_wallet
                    .as_deref()
                    .filter(|w| !w.trim().is_empty())
                    .ok_or_else(|| {
                        "Enter a valid 0x Base payout wallet address first.".to_owned()
                    })?;
                let (_, colony) = self.antseed_slot();
                let rt = self.runtime_bridge().handle();
                let code = colony.sign_payout_link_code(&rt, wallet)?;
                Ok(AntseedActionOutcome {
                    action: act.into(),
                    summary: "Signed antseed-link payout code for verified pool contract.".into(),
                    detail: Some(format!("Payout wallet {wallet}")),
                    payout_code: Some(code),
                })
            })(),
            "authorize_self" | "buyer_withdraw" | "seller_register" | "stake" | "extend"
            | "max_lock" | "claim_rewards" | "withdraw" => (|| {
                let cli = resolve_antseed_cli_and_node(&home);
                let cli_path = cli
                    .cli_path
                    .as_deref()
                    .map(Path::new)
                    .ok_or_else(|| cli.install_hint.clone())?;
                let mut cli_args: Vec<String> = match act {
                    "authorize_self" => vec!["buyer".into(), "authorize".into()],
                    "buyer_withdraw" => vec!["buyer".into(), "withdraw".into()],
                    "seller_register" => vec!["seller".into(), "register".into()],
                    "stake" => vec!["ants".into(), "stake".into()],
                    "extend" => vec!["ants".into(), "extend".into()],
                    "max_lock" => vec!["ants".into(), "max-lock".into()],
                    "claim_rewards" => vec!["ants".into(), "claim".into()],
                    "withdraw" => vec!["ants".into(), "withdraw".into()],
                    _ => unreachable!(),
                };
                if let Some(amt) = req
                    .amount_usdc
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !amt.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                        return Err("Amount must be a plain decimal number.".into());
                    }
                    cli_args.push("--amount".into());
                    cli_args.push(amt.to_owned());
                }
                let refs: Vec<&str> = cli_args.iter().map(String::as_str).collect();
                let output = run_antseed_cli_bounded(cli_path, &refs, CLI_CMD_TIMEOUT_SECS)?;
                Ok(AntseedActionOutcome {
                    action: act.into(),
                    summary: format!("Executed `antseed {}` with owner approval.", refs.join(" ")),
                    detail: (!output.is_empty()).then_some(output),
                    payout_code: None,
                })
            })(),
            other => Err(format!("Unsupported Antseed execution action: {other}")),
        };

        if let Some(ref pid) = req.proposal_id {
            let next_st = if result.is_ok() { "approved" } else { "failed" };
            let _ = mark_antseed_proposal_status(&data_dir, pid, next_st);
        }
        {
            let mut g = self.inner.lock().expect("service lock");
            let status_txt = if result.is_ok() { "ok" } else { "err" };
            let _ = g.ledger.record_audit(
                "antseed",
                0,
                "antseed_owner_action",
                &format!(
                    "Antseed {act} ({status_txt}, approval {}).",
                    binding.approval_id
                ),
            );
        }
        let _ = self.antseed_sync_runtime_health(false);
        result
    }

    /// P2: Records genuine observed serving activity for Darkbloom or Malibu into the shared
    /// `Work -> Overview` heatmap store (strictly non-zero deltas; never called on idle reads).
    pub fn record_work_provider_serving_activity(
        &self,
        provider: &str,
        events_delta: u32,
        serving_minutes_delta: u32,
    ) -> Result<(), String> {
        let data_dir = self.data_dir();
        record_work_provider_activity(
            &data_dir,
            provider,
            events_delta,
            serving_minutes_delta,
            Utc::now(),
        )
    }
}
