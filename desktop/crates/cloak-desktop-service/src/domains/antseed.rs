//! Cross-platform Antseed Buyer/Seller process supervisor, OS-owner-presence +
//! `ApprovalBindingV3` verifier repair & wallet/ANTS execution, Try/Ask, and Colony lifecycle
//! coordination for `DesktopService`.
//!
//! Service owns permissions, owner presence, `ApprovalBindingV3` revalidation, audit logging,
//! process cancellation/teardown, and `MemoryGovernor` work leases; pack-specific CLI execution,
//! wallet parsing, health snapshot formatting, and Colony protocol logic live in
//! `cloak-pack-p2p-serving` when enabled.

use cloak_core::antseed_mcp as am;
use cloak_core::antseed_x402::{
    AntseedDepositWatchSnapshot, AntseedGatewayProbe, AntseedPendingTopupSummary,
};
use cloak_core::x402_exact::CloakEvmWalletOption;
use serde::{Deserialize, Serialize};

use crate::domains::antseed_colony::ColonyRuntimeSnapshot;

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
    #[serde(default)]
    pub gateway_state: String,
    #[serde(default)]
    pub gateway_owned: bool,
    #[serde(default)]
    pub gateway_key_configured: bool,
    #[serde(default)]
    pub gateway_key_hint: Option<String>,
    #[serde(default)]
    pub pending_x402_topup: Option<AntseedPendingTopupSummary>,
    #[serde(default)]
    pub cloak_evm_wallets: Vec<CloakEvmWalletOption>,
    pub colony: ColonyRuntimeSnapshot,
    #[serde(default)]
    pub colony_worker_ready: bool,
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
#[serde(default, rename_all = "camelCase")]
pub struct AntseedDesktopWalletSnapshot {
    pub cli_ready: bool,
    pub wallet_address: Option<String>,
    pub usdc_balance: Option<String>,
    pub deposits_available: Option<String>,
    pub deposits_reserved: Option<String>,
    pub eth_gas_balance: Option<String>,
    pub deposit_summary: Option<String>,
    pub deposit_qr_uri: Option<String>,
    pub gateway: Option<AntseedGatewayProbe>,
    pub cloak_evm_wallets: Vec<CloakEvmWalletOption>,
    pub pending_x402_topup: Option<AntseedPendingTopupSummary>,
    pub deposit_watch: Option<AntseedDepositWatchSnapshot>,
    pub ants_summary: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AntseedActionRequest {
    pub action: String,
    pub proposal_id: Option<String>,
    pub require_verifier: bool,
    pub amount_usdc: Option<String>,
    pub payout_wallet: Option<String>,
    pub destination: Option<String>,
    pub payer_wallet_kind: Option<String>,
    pub expected_payer: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AntseedActionOutcome {
    pub action: String,
    pub summary: String,
    pub detail: Option<String>,
    pub payout_code: Option<String>,
    pub console_url: Option<String>,
    pub tx_url: Option<String>,
}

#[cfg(feature = "pack-p2p-serving")]
mod enabled {
    use std::collections::VecDeque;
    use std::ffi::OsString;
    use std::io::{BufRead as _, BufReader, Read};
    use std::path::{Path, PathBuf};
    use std::process::Child;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant, SystemTime};

    use chrono::Utc;
    use cloak_core::{
        antseed_mcp as am,
        antseed_x402::{
            ANTSEED_GATEWAY_KEY_CREDENTIAL_ID, ANTSEED_GATEWAY_TOPUP_URL,
            AntseedDepositWatchSnapshot, AntseedPendingTopupSummary, AntseedX402TopupOutcome,
            build_antseed_deposit_qr_uri, clear_expired_pending_x402_topup,
            execute_antseed_x402_topup, parse_antseed_topup_usd,
            parse_buyer_deposit_watch_snapshot, probe_antseed_gateway,
            read_pending_x402_topup_readonly, resume_pending_antseed_x402_topup,
            set_buyer_deposit_watch_mode, validate_basescan_tx_url,
        },
        approval_contract::{
            APPROVAL_BINDING_SCHEMA_VERSION, ApprovalBindingV3, ApprovalStage,
            ExecutionRevalidationInput, verify_approval_binding_for_execution,
        },
        colony_e2e::ColonyPlan,
        colony_transport::{
            AntseedTryAskOutcome, fetch_buyer_deposit_status, try_ask_antseed_buyer,
        },
        credentials::{EncryptedCredentialStore, WalletSigningKey},
        jcs::sha256_prefixed_jcs,
        memory_governor::{LeasePriority, Preemptibility, WorkLeaseKind},
        security_profile::SecurityProfile,
        storage::{ProcessJobObject, SecretStore, spawn_managed_child, with_file_lock},
        vault::WalletKind,
        x402_exact::{CloakEvmWalletOption, fetch_base_usdc_balances_batch},
    };
    use cloak_pack_p2p_serving::antseed::{
        AntseedRuntimeHealthArgs, CLI_CMD_TIMEOUT_SECS, antseed_cli_cmd,
        build_and_write_antseed_runtime_health, create_antseed_gateway_topup_key,
        fetch_antseed_console_link, format_buyer_deposit_summary, read_antseed_wallet_cli_status,
        resolve_antseed_cli_action_args, run_antseed_cli_bounded,
    };
    use serde_json::{Value, json};
    use uuid::Uuid;

    use super::{
        AntseedActionOutcome, AntseedActionRequest, AntseedDesktopWalletSnapshot,
        AntseedRuntimeStatus, AntseedVerifierRepairOutcome,
    };
    use crate::domains::agent_home::{live_posture_from_meta, resolve_live_policy_for_mutation};
    use crate::domains::antseed_colony::ColonyWorkerController;
    use crate::domains::workspace_agent::runtime::{
        load_app_wallet_readonly, load_provider_api_key_readonly,
    };
    use crate::service::{
        BoundedPathCache, DesktopService, ServiceInner, lock_unpoisoned, wire_to_profile,
    };

    const MAX_LOG_LINES: usize = 40;

    struct ManagedAntseedProcess {
        child: Child,
        job: Option<ProcessJobObject>,
        require_verifier: bool,
    }

    impl ManagedAntseedProcess {
        fn is_alive(&mut self) -> bool {
            matches!(self.child.try_wait(), Ok(None))
        }

        fn stop_gracefully(&mut self) -> bool {
            #[cfg(unix)]
            if let Ok(pid @ 2..) = libc::pid_t::try_from(self.child.id()) {
                unsafe {
                    let _ = libc::kill(pid, libc::SIGTERM);
                }
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut backoff = Duration::from_millis(2);
            loop {
                if !self.is_alive() {
                    if let Some(ref j) = self.job {
                        j.disarm();
                    }
                    return true;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                std::thread::sleep(backoff.min(remaining));
                backoff = (backoff * 2).min(Duration::from_millis(50));
            }
            let _ = self.child.kill();
            let exited = self.child.wait().is_ok() || !self.is_alive();
            if let Some(ref j) = self.job {
                j.terminate_all();
            }
            exited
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

        fn stop(&mut self) -> bool {
            let Some(mut old) = self.proc.take() else {
                self.state = "off".into();
                return true;
            };
            if old.stop_gracefully() {
                self.state = "off".into();
                true
            } else {
                self.proc = Some(old);
                self.state = "failed".into();
                false
            }
        }

        fn start(
            &mut self,
            cli: &Path,
            args: &[&str],
            logs: Arc<Mutex<VecDeque<String>>>,
        ) -> Result<(), String> {
            if !self.stop() {
                return Err("Previous Antseed process did not exit cleanly.".into());
            }
            let proc = spawn_antseed_process(cli, args, logs)
                .inspect_err(|_| self.state = "failed".into())?;
            self.proc = Some(proc);
            self.state = "on".into();
            Ok(())
        }
    }

    struct AntseedSupervisorInner {
        buyer: ManagedSlot,
        seller: ManagedSlot,
        gateway: ManagedSlot,
        last_error: Option<String>,
        logs: Arc<Mutex<VecDeque<String>>>,
    }

    fn require_local_port(port: u16, label: &str) -> Result<(), String> {
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .map(|_| ())
            .map_err(|_| {
                format!("Port {port} is unavailable. Stop any external {label} and try again.")
            })
    }

    impl AntseedSupervisorInner {
        fn start_buyer(&mut self, cli: &Path, require_verifier: bool) -> Result<(), String> {
            let res = if !self.buyer.stop() {
                Err("Previous Antseed buyer did not exit cleanly.".into())
            } else if require_verifier {
                require_local_port(8377, "buyer").and_then(|()| {
                    self.buyer.start(
                        cli,
                        &["buyer", "start", "--require-verifier"],
                        Arc::clone(&self.logs),
                    )
                })
            } else {
                self.buyer
                    .start(cli, &["buyer", "start"], Arc::clone(&self.logs))
            };
            if res.is_err() {
                self.buyer.state = "failed".into();
            } else {
                self.last_error = None;
            }
            res
        }

        fn start_gateway(&mut self, cli: &Path) -> Result<(), String> {
            // Stop any standalone owned buyer so `antseed gateway start` supervises the paired
            // buyer on 127.0.0.1:8377 with the shared buyer-control secret for x402 top-ups.
            let res = if !self.gateway.stop() {
                Err("Previous Antseed gateway did not exit cleanly.".into())
            } else if self.buyer.reap().is_some() && !self.buyer.stop() {
                Err(
                    "Owned standalone Antseed buyer did not stop cleanly before starting gateway."
                        .into(),
                )
            } else {
                const GATEWAY_ARGS: &[&str] = &[
                    "gateway",
                    "start",
                    "--host",
                    "127.0.0.1",
                    "--port",
                    "8379",
                    "--buyer-port",
                    "8377",
                ];
                require_local_port(8379, "Antseed gateway").and_then(|()| {
                    self.gateway
                        .start(cli, GATEWAY_ARGS, Arc::clone(&self.logs))
                })
            };
            if res.is_err() {
                self.gateway.state = "failed".into();
            } else {
                self.last_error = None;
            }
            res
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
                    gateway: ManagedSlot::new(),
                    last_error: None,
                    logs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES))),
                })),
                colony: ColonyWorkerController::new(data_dir),
            }
        }
    }

    // Ordered Base payers. IDs are persisted, labels are for display only.
    const BASE_X402_WALLETS: [(WalletKind, &str, &str); 3] = [
        (WalletKind::Tempo, "tempo", "Boundless"),
        (WalletKind::Surplus, "surplus", "Surplus"),
        (WalletKind::Venice, "venice", "Venice"),
    ];

    impl AntseedDesktopWalletSnapshot {
        pub fn payer_label(id: &str) -> &'static str {
            BASE_X402_WALLETS
                .into_iter()
                .find(|(_, key, _)| *key == id)
                .map_or("Cloak EVM", |(_, _, label)| label)
        }
    }

    /// Reuse encrypted Base accounts without creating a separate wallet store.
    fn load_provider_wallet_readonly(
        id: &str,
        dir: &Path,
        ro: Option<&Path>,
    ) -> Result<Option<(String, WalletSigningKey)>, String> {
        load_app_wallet_readonly(&format!("antseed.{id}"), dir, ro)
    }

    fn list_base_x402_wallets_readonly(
        data_dir: &Path,
        ro: Option<&Path>,
    ) -> Vec<CloakEvmWalletOption> {
        BASE_X402_WALLETS
            .into_iter()
            .filter_map(|(_, id, _)| {
                let (address, _) = load_provider_wallet_readonly(id, data_dir, ro).ok()??;
                Some(CloakEvmWalletOption {
                    kind: id.to_owned(),
                    address,
                    usdc_micro: None,
                })
            })
            .collect()
    }

    fn resolve_base_x402_wallet_readonly(
        preferred: Option<&str>,
        data_dir: &Path,
        ro: Option<&Path>,
    ) -> Result<(&'static str, String, WalletSigningKey), String> {
        if let Some(pref) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
            let requested = if pref.eq_ignore_ascii_case("boundless") {
                "tempo"
            } else {
                pref
            };
            let (kind, id, _) = BASE_X402_WALLETS
                .into_iter()
                .find(|(_, id, _)| id.eq_ignore_ascii_case(requested))
                .ok_or_else(|| format!("Unsupported Cloak Base EVM wallet kind '{pref}'."))?;
            let (addr, key) = load_provider_wallet_readonly(id, data_dir, ro)?
                .ok_or_else(|| format!("{} is not set up in Cloak yet.", kind.title()))?;
            return Ok((id, addr, key));
        }
        for (_, id, _) in BASE_X402_WALLETS {
            if let Some((addr, key)) = load_provider_wallet_readonly(id, data_dir, ro)? {
                return Ok((id, addr, key));
            }
        }
        Err(concat!(
            "No Cloak Base EVM wallet is set up yet. Create or fund a Boundless, ",
            "Surplus, or Venice wallet in Cloud / Private Funds, or scan the Base USDC QR code."
        )
        .into())
    }

    fn pending_topup_summary(dir: &Path) -> Option<AntseedPendingTopupSummary> {
        let record = read_pending_x402_topup_readonly(dir).ok()??;
        Some(AntseedPendingTopupSummary::from(&record))
    }

    fn load_antseed_gateway_key_readonly(
        data_dir: &Path,
        ro: Option<&Path>,
    ) -> Result<Option<String>, String> {
        Ok(
            load_provider_api_key_readonly(ANTSEED_GATEWAY_KEY_CREDENTIAL_ID, data_dir, ro)?
                .map(|(k, _)| k),
        )
    }

    fn save_antseed_gateway_key_encrypted(dir: &Path, secret: String) -> Result<(), String> {
        let cred_path = dir.join("credentials.enc");
        with_file_lock(&cred_path, || {
            let mut store = EncryptedCredentialStore::open(&cred_path, SecretStore::new(dir))
                .map_err(|e| std::io::Error::other(e.to_string()))?;
            store
                .set_provider_api_key(ANTSEED_GATEWAY_KEY_CREDENTIAL_ID, Some(secret))
                .map_err(|e| std::io::Error::other(e.to_string()))
        })
        .map_err(|e: std::io::Error| {
            format!("Created Antseed gateway key but failed to save encrypted copy: {e}")
        })
    }

    fn map_x402_topup_outcome(
        act: &str,
        res: AntseedX402TopupOutcome,
        wallet_tag: Option<&str>,
    ) -> Result<AntseedActionOutcome, String> {
        match res {
            AntseedX402TopupOutcome::Paid {
                topped_up_usd,
                transaction,
                credits_available,
                ..
            } => {
                let summary = match wallet_tag {
                    Some(wk) => format!(
                        "Paid ${topped_up_usd} USDC via Antseed seller relayers ({wk} wallet). \
                         Credits arrive {credits_available} (-$0.05 sweep fee)."
                    ),
                    None => format!(
                        "Confirmed ${topped_up_usd} USDC top-up on Base. Credits arrive {credits_available}."
                    ),
                };
                Ok(AntseedActionOutcome {
                    action: act.into(),
                    summary,
                    detail: (!transaction.is_empty()).then_some(format!("Base tx {transaction}")),
                    tx_url: validate_basescan_tx_url(&transaction),
                    ..Default::default()
                })
            }
            AntseedX402TopupOutcome::Pending {
                amount_usd,
                retry_after_secs,
                message,
                ..
            } => Ok(AntseedActionOutcome {
                action: act.into(),
                summary: format!(
                    "Top-up of ${amount_usd} USDC is settling via Antseed seller relayers. \
                         Recheck in {retry_after_secs}s — retries charge once."
                ),
                detail: Some(message),
                ..Default::default()
            }),
            AntseedX402TopupOutcome::Refused { message, .. } => Err(message),
        }
    }

    fn mask_gateway_key_hint(raw: &str) -> String {
        let t = raw.trim();
        let n = t.chars().count();
        if n < 12 {
            return "•••••• (saved)".into();
        }
        let pre: String = t.chars().take(8).collect();
        let suf: String = t.chars().skip(n - 4).collect();
        format!("{pre}••••{suf}")
    }

    fn pipe_logs(
        name: &str,
        reader: impl Read + Send + 'static,
        logs: Arc<Mutex<VecDeque<String>>>,
    ) {
        let _ = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                for line in BufReader::new(reader).lines().map_while(Result::ok) {
                    if !line.trim().is_empty() {
                        let mut g = lock_unpoisoned(&logs);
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
        let mut child = spawn_managed_child(antseed_cli_cmd(cli_path, args))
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
            child,
            job,
            require_verifier: args.contains(&"--require-verifier"),
        })
    }

    fn home_dir_fallback(data_dir: &Path) -> PathBuf {
        cloak_core::storage::user_home_dir().unwrap_or_else(|| data_dir.to_path_buf())
    }

    type BinStamp = (PathBuf, (SystemTime, u64));
    type AntseedCliCache = (
        Option<OsString>,
        BinStamp,
        BinStamp,
        am::AntseedCliDetection,
    );

    fn bin_stamp(raw: Option<&str>) -> Option<BinStamp> {
        let p = Path::new(raw?);
        Some((
            std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()),
            cloak_core::storage::file_stamp(p)?,
        ))
    }

    fn cached_resolve_antseed_cli_and_node(home: &Path) -> am::AntseedCliDetection {
        static CACHE: BoundedPathCache<AntseedCliCache> = BoundedPathCache::new();
        let path_env = std::env::var_os("PATH");
        if let Some((pe, cs, ns, det)) = CACHE.get(home)
            && pe == path_env
            && bin_stamp(det.cli_path.as_deref()) == Some(cs)
            && bin_stamp(det.node_path.as_deref()) == Some(ns)
        {
            return det;
        }
        let det = am::resolve_antseed_cli_and_node(home);
        if det.cli_installed
            && det.cli_version.is_some()
            && det.node_version.is_some()
            && let (Some(cs), Some(ns)) = (
                bin_stamp(det.cli_path.as_deref()),
                bin_stamp(det.node_path.as_deref()),
            )
        {
            CACHE.insert(home.to_path_buf(), (path_env, cs, ns, det.clone()));
        }
        det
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
            Ok((g.data_dir(), g.meta.service_generation))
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
                let _ = am::mark_antseed_proposal_status(
                    dir,
                    pid,
                    if ok { "approved" } else { "failed" },
                );
            }
            let _ = self
                .lock_inner()
                .ledger
                .record_audit("antseed", 0, ev, detail);
            let _ = self.antseed_sync_runtime_health(false);
        }

        pub fn antseed_sync_runtime_health(&self, probe_host: bool) -> AntseedRuntimeStatus {
            let (sup, colony, dir, dl, ro_dir) = {
                let g = self.lock_inner();
                let dl = g
                    .readonly_host_snapshot
                    .local_models
                    .iter()
                    .filter(|m| m.installed)
                    .count() as u32;
                (
                    Arc::clone(&g.antseed.sup),
                    g.antseed.colony.clone(),
                    g.data_dir(),
                    dl,
                    g.readonly_host_dir.clone(),
                )
            };
            let home = home_dir_fallback(&dir);
            let ((cli, verifier), (colony_snap, colony_worker_ready), gw_key, pending, wallets) =
                std::thread::scope(|sc| {
                    let cli_t = sc.spawn(|| {
                        let cli = cached_resolve_antseed_cli_and_node(&home);
                        let ver = am::inspect_antseed_verifier_drift(
                            cli.cli_path.as_deref().map(Path::new),
                            &home,
                        );
                        (cli, ver)
                    });
                    let col_t = sc.spawn(|| {
                        (
                            colony.snapshot(probe_host),
                            colony.has_worker_identity().unwrap_or(false),
                        )
                    });
                    let gw = load_antseed_gateway_key_readonly(&dir, ro_dir.as_deref())
                        .ok()
                        .flatten();
                    (
                        cli_t.join().unwrap_or_else(|_| {
                            (
                                am::AntseedCliDetection::default(),
                                am::inspect_antseed_verifier_drift(None, &home),
                            )
                        }),
                        col_t
                            .join()
                            .unwrap_or_else(|_| (colony.snapshot(false), false)),
                        gw,
                        pending_topup_summary(&dir),
                        list_base_x402_wallets_readonly(&dir, ro_dir.as_deref()),
                    )
                });
            let status = {
                let mut s = sup.lock().expect("antseed sup lock");
                let (bver, seller_owned, gateway_owned) = (
                    s.buyer.reap(),
                    s.seller.reap().is_some(),
                    s.gateway.reap().is_some(),
                );
                let recent_logs = lock_unpoisoned(&s.logs).iter().cloned().collect();
                AntseedRuntimeStatus {
                    cli,
                    verifier,
                    buyer_state: s.buyer.state.clone(),
                    buyer_owned: bver.is_some(),
                    buyer_require_verifier: bver.unwrap_or(false),
                    seller_state: s.seller.state.clone(),
                    seller_owned,
                    gateway_state: s.gateway.state.clone(),
                    gateway_owned,
                    gateway_key_configured: gw_key.is_some(),
                    gateway_key_hint: gw_key.as_deref().map(mask_gateway_key_hint),
                    pending_x402_topup: pending,
                    cloak_evm_wallets: wallets,
                    colony: colony_snap,
                    colony_worker_ready,
                    last_error: s.last_error.clone(),
                    recent_logs,
                }
            };
            build_and_write_antseed_runtime_health(
                &dir,
                AntseedRuntimeHealthArgs {
                    cli: &status.cli,
                    os_name: self.platform_capabilities().os,
                    buyer_state: &status.buyer_state,
                    seller_state: &status.seller_state,
                    gateway_state: &status.gateway_state,
                    gateway_topup_enabled: status.gateway_key_configured,
                    x402_pending_topup: status.pending_x402_topup.is_some(),
                    colony: &status.colony,
                    downloaded_cloak_model_count: dl,
                },
            );
            status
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

        fn check_posture_inner(
            g: &ServiceInner,
            scope: (u64, u64),
            action: &str,
        ) -> Result<(), String> {
            if g.meta.locked
                || g.meta.offline_session_enforced
                || wire_to_profile(&g.meta.security_profile) != SecurityProfile::PrivateCloud
                || (g.meta.service_generation, g.meta.policy_epoch) != scope
            {
                return Err(format!(
                    "Session or security posture changed before {action}."
                ));
            }
            Ok(())
        }

        fn ensure_authorized_posture_live(
            &self,
            scope: (u64, u64),
            action: &str,
        ) -> Result<(), String> {
            Self::check_posture_inner(&self.lock_inner(), scope, action)
        }

        pub fn antseed_enforce_policy_teardown(&self, reason: &str) {
            let (sup, colony) = self.antseed_slot();
            let (had_colony, rt) = (
                colony.snapshot(false).phase != "idle",
                self.runtime_bridge().handle(),
            );
            let (had_proc, b_ok, s_ok, g_ok, c_ok) = {
                let mut s = sup.lock().expect("antseed sup lock");
                let had =
                    s.buyer.proc.is_some() || s.seller.proc.is_some() || s.gateway.proc.is_some();
                let AntseedSupervisorInner {
                    buyer,
                    seller,
                    gateway,
                    ..
                } = &mut *s;
                let (b, se, g, c) = std::thread::scope(|sc| {
                    let bt = sc.spawn(|| buyer.stop());
                    let st = sc.spawn(|| seller.stop());
                    let ct = sc.spawn(|| colony.stop_and_confirm(&rt, reason));
                    let g = gateway.stop();
                    (
                        bt.join().unwrap_or(false),
                        st.join().unwrap_or(false),
                        g,
                        ct.join().unwrap_or(false),
                    )
                });
                (had, b, se, g, c)
            };
            let errs: Vec<&str> = [
                (!b_ok, "Antseed buyer stop unconfirmed"),
                (!s_ok, "Antseed seller stop unconfirmed"),
                (!g_ok, "Antseed gateway stop unconfirmed"),
                (
                    !c_ok,
                    "Colony stop unconfirmed; memory lease retained until worker exits",
                ),
            ]
            .into_iter()
            .filter_map(|(failed, msg)| failed.then_some(msg))
            .collect();
            if !errs.is_empty() {
                sup.lock().expect("antseed sup lock").last_error = Some(errs.join("; "));
            }
            if had_proc || had_colony || !errs.is_empty() {
                let _ = self.antseed_sync_runtime_health(false);
            }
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

        pub fn antseed_colony_provision_worker(
            &self,
            generation: u64,
            backup: cloak_core::credentials::NewWalletBackup,
        ) -> Result<AntseedActionOutcome, String> {
            self.verify_wallet_owner(generation, "Back up the Antseed Colony payout key")?;
            let dir = self.data_dir();
            let colony = self.antseed_slot().1;
            let existed = colony.has_worker_identity()?;
            let addr = colony.provision_worker_identity(backup)?;
            let summary = if existed {
                "Colony worker key backed up and verified."
            } else {
                "Colony worker key ready · Backup verified."
            };
            self.record_antseed_outcome(
                &dir,
                None,
                true,
                "antseed_colony_worker_backup",
                &format!("Antseed Colony worker backup verified ({addr})."),
            );
            Ok(AntseedActionOutcome {
                action: "colony_provision_worker".into(),
                summary: summary.into(),
                detail: Some(addr),
                ..Default::default()
            })
        }

        fn authorize_antseed_effect(
            &self,
            op_id: &str,
            stage: ApprovalStage,
            dest: &str,
            reason: &str,
            currency: &str,
            args_val: &Value,
        ) -> Result<(ApprovalBindingV3, (u64, u64)), String> {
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
            let (post_posture, exp_meta_epoch) = {
                let mut g = self.lock_inner();
                if ev.simulated
                    || g.meta.locked
                    || g.meta.service_generation != exp_gen
                    || !g.is_presence_authorized(
                        self.owner_principal_id,
                        &self.device_id,
                        &ev,
                        true,
                    )
                {
                    return Err(
                        "Session or security posture changed during owner confirmation.".into(),
                    );
                }
                (live_posture_from_meta(&g.meta), g.meta.policy_epoch)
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
            Ok((binding, (exp_gen, exp_meta_epoch)))
        }

        pub fn antseed_repair_verifier_authenticated(
            &self,
            pinned_version: &str,
            proposal_id: Option<&str>,
        ) -> Result<AntseedVerifierRepairOutcome, String> {
            let (pin, dir) = (pinned_version.trim(), self.data_dir());
            let (home, pkg) = (
                home_dir_fallback(&dir),
                format!("@antseed/antseed-verifier@{pin}"),
            );
            let (binding, scope) = self.authorize_antseed_effect(
                "antseed.verifier_repair",
                ApprovalStage::Execute,
                &format!("npm:{pkg}"),
                &format!("Prepare pinned {pkg} with --ignore-scripts"),
                "USD",
                &json!({
                    "package": "@antseed/antseed-verifier",
                    "version": pin,
                    "pluginsDir": home.join(".antseed/plugins").display().to_string(),
                }),
            )?;
            let record = |ok, ev, msg: &str| {
                self.record_antseed_outcome(&dir, proposal_id, ok, ev, msg);
            };
            let status =
                am::repair_antseed_verifier_pinned(None, &home, pin, Duration::from_secs(120))
                    .inspect_err(|e| {
                        record(
                            false,
                            "antseed_verifier_repair_failed",
                            &format!(
                                "Failed preparing {pkg} (approval {}): {e}",
                                binding.approval_id
                            ),
                        );
                    })?;
            let mut buyer_restarted = false;
            let mut restart_error = None;
            let cli = cached_resolve_antseed_cli_and_node(&home);
            if let Some(p) = cli.cli_path.as_deref().map(Path::new) {
                let (sup, _) = self.antseed_slot();
                let mut s = sup.lock().expect("antseed sup lock");
                if s.buyer.reap().is_some() {
                    let res = self
                        .ensure_authorized_posture_live(scope, "restarting Antseed buyer")
                        .inspect_err(|_| {
                            let _ = s.buyer.stop();
                        })
                        .and_then(|()| s.start_buyer(p, true));
                    match res {
                        Ok(()) => buyer_restarted = true,
                        Err(e) => {
                            s.last_error = Some(e.clone());
                            restart_error = Some(e);
                        }
                    }
                }
            }
            if let Some(err) = restart_error {
                record(
                    false,
                    "antseed_verifier_repaired",
                    &format!(
                        "Prepared {pkg}, but buyer restart failed (approval {}): {err}",
                        binding.approval_id
                    ),
                );
                return Err(format!(
                    "Prepared {pkg}, but restarting the Antseed buyer failed: {err}"
                ));
            }
            record(
                true,
                "antseed_verifier_repaired",
                &format!(
                    "Prepared {pkg} (approval {}, buyer_restarted={buyer_restarted}).",
                    binding.approval_id
                ),
            );
            let summary = if buyer_restarted {
                format!("Verified {pkg} and restarted owned Antseed buyer with --require-verifier.")
            } else {
                format!(
                    "Verified {pkg} with owner approval. Start buyer with verification required."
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
                let buyer = self
                    .antseed_slot()
                    .0
                    .lock()
                    .expect("antseed sup lock")
                    .buyer
                    .reap();
                match buyer {
                    Some(true) => {}
                    Some(false) => {
                        return Err("Restart the buyer with verification before asking.".into());
                    }
                    None => {
                        return Err("Start a managed buyer with verification before asking.".into());
                    }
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

        fn antseed_read_posture(&self) -> (bool, bool, PathBuf, Option<PathBuf>) {
            let g = self.lock_inner();
            let net_ok = !g.meta.offline_session_enforced
                && wire_to_profile(&g.meta.security_profile) == SecurityProfile::PrivateCloud;
            (
                g.meta.locked,
                net_ok,
                g.data_dir(),
                g.readonly_host_dir.clone(),
            )
        }

        pub fn antseed_poll_deposit_watch(
            &self,
            set_active_mode: Option<bool>,
        ) -> Option<AntseedDepositWatchSnapshot> {
            let (locked, net_ok, dir, _) = self.antseed_read_posture();
            if locked {
                return None;
            }
            let pending = pending_topup_summary(&dir);
            let h = self.runtime_bridge().handle();
            if let Some(active) = set_active_mode
                && (!active || net_ok)
            {
                let _ = h.block_on(set_buyer_deposit_watch_mode(active, Duration::from_secs(2)));
            }
            if !net_ok {
                return None;
            }
            let dep = h.block_on(fetch_buyer_deposit_status(Duration::from_secs(3)));
            Some(parse_buyer_deposit_watch_snapshot(
                dep.as_ref(),
                pending.as_ref(),
            ))
        }

        pub fn antseed_read_desktop_wallet_status(
            &self,
            selected: Option<&str>,
        ) -> AntseedDesktopWalletSnapshot {
            let (locked, net_ok, dir, ro_dir) = self.antseed_read_posture();
            if locked {
                return AntseedDesktopWalletSnapshot {
                    error: Some(
                        "Unlock Cloak to inspect Base wallet, x402 Gateway, & ANTS status.".into(),
                    ),
                    ..Default::default()
                };
            }
            let home = home_dir_fallback(&dir);
            let mut cloak_evm_wallets = list_base_x402_wallets_readonly(&dir, ro_dir.as_deref());
            let gw_key = load_antseed_gateway_key_readonly(&dir, ro_dir.as_deref())
                .ok()
                .flatten();
            let pending_x402_topup = pending_topup_summary(&dir);
            let cli_det = cached_resolve_antseed_cli_and_node(&home);
            let has_cli = cli_det.cli_path.is_some();
            // Never bundle independent wallet addresses into a balance request.
            let selected_idx = cloak_evm_wallets
                .iter()
                .position(|w| Some(w.kind.as_str()) == selected);
            let selected_addr = net_ok
                .then(|| selected_idx.map(|i| cloak_evm_wallets[i].address.clone()))
                .flatten();
            let h = self.runtime_bridge().handle();
            let ((usdc_micro, gateway, deposit), cli_data) = std::thread::scope(|sc| {
                let cli_t = has_cli.then(|| sc.spawn(|| read_antseed_wallet_cli_status(&home)));
                let net = h.block_on(async {
                    tokio::join!(
                        async {
                            let a = selected_addr.as_ref()?;
                            fetch_base_usdc_balances_batch(
                                std::slice::from_ref(a),
                                Duration::from_secs(4),
                            )
                            .await
                            .into_iter()
                            .next()
                            .flatten()
                        },
                        probe_antseed_gateway(gw_key.as_deref(), Duration::from_secs(3)),
                        async {
                            has_cli.then_some(())?;
                            fetch_buyer_deposit_status(Duration::from_secs(3)).await
                        },
                    )
                });
                (net, cli_t.and_then(|t| t.join().ok()))
            });
            if let Some(i) = selected_idx {
                cloak_evm_wallets[i].usdc_micro = usdc_micro;
            }
            // The gateway can supply a QR and pending status even without the CLI.
            let mut snapshot = AntseedDesktopWalletSnapshot {
                cloak_evm_wallets,
                pending_x402_topup,
                ..Default::default()
            };
            if let Some(d) = cli_data {
                snapshot.error = d.error;
                if snapshot.error.is_none() {
                    snapshot.deposit_summary = deposit.as_ref().map(format_buyer_deposit_summary);
                    snapshot.cli_ready = d.cli_ready;
                    snapshot.wallet_address = d.wallet_address;
                    snapshot.usdc_balance = d.usdc_balance.or_else(|| gateway.wallet_usd.clone());
                    snapshot.deposits_available = d
                        .deposits_available
                        .or_else(|| gateway.available_usd.clone());
                    snapshot.deposits_reserved = d.deposits_reserved;
                    snapshot.eth_gas_balance = d.eth_gas_balance;
                    snapshot.ants_summary = d.ants_summary;
                }
            } else {
                snapshot.error = Some(cli_det.install_hint);
            }
            snapshot.deposit_watch = Some(parse_buyer_deposit_watch_snapshot(
                deposit.as_ref(),
                snapshot.pending_x402_topup.as_ref(),
            ));
            snapshot.wallet_address = snapshot
                .wallet_address
                .or_else(|| gateway.buyer_address.clone());
            snapshot.deposit_qr_uri = snapshot
                .wallet_address
                .as_deref()
                .and_then(|a| build_antseed_deposit_qr_uri(a, None).ok());
            snapshot.gateway = Some(gateway);
            snapshot
        }

        fn start_antseed_slot(
            &self,
            scope: (u64, u64),
            action: &str,
            start: impl FnOnce(&mut AntseedSupervisorInner) -> Result<(), String>,
        ) -> Result<(), String> {
            let (sup, _) = self.antseed_slot();
            let mut s = sup.lock().expect("antseed sup lock");
            self.ensure_authorized_posture_live(scope, action)?;
            start(&mut s).inspect_err(|e| s.last_error = Some(e.clone()))
        }

        fn setup_gateway_topup_key(
            &self,
            cli: &Path,
            dir: &Path,
            scope: (u64, u64),
        ) -> Result<(String, String), String> {
            self.ensure_authorized_posture_live(scope, "creating Antseed gateway top-up key")?;
            let (key_id, secret) = create_antseed_gateway_topup_key(cli)?;
            let hint = mask_gateway_key_hint(&secret);
            save_antseed_gateway_key_encrypted(dir, secret)?;
            self.door_gateway_reload_credentials();
            Ok((key_id, hint))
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
            let outcome_detail = |summary: String, detail: Option<String>| AntseedActionOutcome {
                action: act.into(),
                summary,
                detail,
                ..Default::default()
            };
            let fast: Option<Result<String, String>> = match act {
                "buyer_stop" | "seller_stop" | "gateway_stop" | "colony_stop" => {
                    let (sup, colony) = self.antseed_slot();
                    let res = if act == "colony_stop" {
                        if colony
                            .stop_and_confirm(&self.runtime_bridge().handle(), "Stopped by owner.")
                        {
                            Ok(
                                "Stopped Antseed Colony worker and released MemoryGovernor lease."
                                    .into(),
                            )
                        } else {
                            Err("Colony stop unconfirmed; memory lease retained until worker exits.".into())
                        }
                    } else {
                        let mut s = sup.lock().expect("antseed sup lock");
                        let (lbl, ok) = match act {
                            "buyer_stop" => ("buyer", s.buyer.stop()),
                            "seller_stop" => ("seller", s.seller.stop()),
                            _ => ("gateway", s.gateway.stop()),
                        };
                        if ok {
                            Ok(format!("Stopped owned Antseed {lbl}."))
                        } else {
                            Err(format!("Could not confirm owned Antseed {lbl} stopped."))
                        }
                    };
                    sup.lock().expect("antseed sup lock").last_error = res.as_ref().err().cloned();
                    Some(res)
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
                let _ = self.antseed_sync_runtime_health(false);
                return Ok(outcome(res?));
            }

            if matches!(
                act,
                "colony_start_paid" | "colony_start" | "colony_link_payout"
            ) {
                self.require_private_cloud_unlocked(&format!("running Antseed {act}"))?;
                if !self.antseed_slot().1.has_worker_identity()? {
                    return Err(
                        "Create and back up the Colony worker key in Work → Antseed → Colony first."
                            .into(),
                    );
                }
            }

            let stage = match act {
                "buyer_withdraw" | "stake" | "extend" | "max_lock" | "claim_rewards"
                | "withdraw" | "authorize_self" | "colony_link_payout" | "x402_topup" => {
                    ApprovalStage::ClaimOrFund
                }
                _ => ApprovalStage::Execute,
            };
            let default_dest = if matches!(act, "x402_topup" | "x402_resume_pending") {
                ANTSEED_GATEWAY_TOPUP_URL
            } else {
                "antseed://base/8453"
            };
            let prompt = match act {
                "x402_topup" => {
                    let payer = req
                        .expected_payer
                        .as_deref()
                        .ok_or("Refresh the selected Base wallet before paying.")?;
                    let (_, amount) =
                        parse_antseed_topup_usd(req.amount_usdc.as_deref().unwrap_or(""))?;
                    format!("Pay {amount} USDC on Base from {payer} for Antseed")
                }
                "colony_start_paid" | "colony_start" => {
                    "Start Antseed Colony serving on this Mac".into()
                }
                "colony_resume" => "Resume Antseed Colony serving".into(),
                "colony_link_payout" => "Sign Antseed Colony payout wallet link".into(),
                "buyer_start" => "Start local Antseed buyer".into(),
                "seller_start" => "Start Antseed direct P2P seller".into(),
                "seller_register" => "Register Antseed direct P2P seller".into(),
                "gateway_bootstrap" => "Enable Antseed x402 Gateway".into(),
                "gateway_key_setup" => "Configure Antseed Gateway top-up key".into(),
                "authorize_self" => "Allow Base USDC withdrawals on Antseed".into(),
                "buyer_withdraw" => "Withdraw Base USDC from Antseed buyer".into(),
                "stake" => "Stake ANTS on Base".into(),
                "claim_rewards" => "Claim ANTS rewards on Base".into(),
                "extend" => "Extend ANTS lock on Base".into(),
                "max_lock" => "Set maximum ANTS lock on Base".into(),
                "withdraw" => "Withdraw unlocked ANTS on Base".into(),
                _ => format!("Confirm Antseed action: {}", act.replace('_', " ")),
            };
            let (binding, scope) = self.authorize_antseed_effect(
                &format!("antseed.{act}"),
                stage,
                req.destination.as_deref().unwrap_or(default_dest),
                &prompt,
                "USDC",
                &json!({
                    "action": act,
                    "requireVerifier": req.require_verifier,
                    "amountUsdc": req.amount_usdc,
                    "payoutWallet": req.payout_wallet,
                    "payerWalletKind": req.payer_wallet_kind,
                    "payerAddress": req.expected_payer,
                }),
            )?;

            let require_cli = |check_ver: bool| -> Result<PathBuf, String> {
                let cli = cached_resolve_antseed_cli_and_node(&home);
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

            let rt = self.runtime_bridge().handle();
            let live = |what| self.ensure_authorized_posture_live(scope, what);
            let ro_dir = self.lock_inner().readonly_host_dir.clone();
            let gw_key = || load_antseed_gateway_key_readonly(&dir, ro_dir.as_deref());
            let setup_key = |p: &Path| self.setup_gateway_topup_key(p, &dir, scope);
            let result: Result<AntseedActionOutcome, String> = (|| match act {
                "gateway_bootstrap" => {
                    let p = require_cli(true)?;
                    let cur_key = gw_key().ok().flatten();
                    let probe = rt.block_on(probe_antseed_gateway(
                        cur_key.as_deref(),
                        Duration::from_secs(2),
                    ));
                    let mut steps = Vec::new();
                    if !probe.reachable {
                        self.start_antseed_slot(scope, "starting Antseed gateway", |s| {
                            s.start_gateway(&p)
                        })?;
                        steps.push("started Gateway (:8379 + Buyer :8377)".to_owned());
                    }
                    if cur_key.is_none() || probe.topup_enabled == Some(false) {
                        let (_, hint) = setup_key(&p)?;
                        steps.push(format!("saved encrypted top-up key ({hint})"));
                    }
                    Ok(outcome(if steps.is_empty() {
                        "Antseed x402 Gateway and top-up key are already active.".into()
                    } else {
                        format!("Antseed x402 ready: {}.", steps.join(" and "))
                    }))
                }
                "x402_clear_expired_pending" => {
                    live("clearing expired pending x402 top-up")?;
                    let (_, msg) = rt.block_on(clear_expired_pending_x402_topup(&dir, true))?;
                    Ok(outcome(msg))
                }
                "gateway_start" => {
                    let p = require_cli(true)?;
                    self.start_antseed_slot(scope, "starting Antseed gateway", |s| {
                        s.start_gateway(&p)
                    })?;
                    Ok(outcome(
                        "Started Antseed Gateway on 127.0.0.1:8379 (x402 seller-relayed top-ups enabled by default)."
                            .into(),
                    ))
                }
                "gateway_key_setup" => {
                    let p = require_cli(true)?;
                    let (key_id, hint) = setup_key(&p)?;
                    Ok(outcome_detail(
                        format!(
                            "Saved encrypted Antseed Gateway key ({hint}) with --allow-topup enabled."
                        ),
                        Some(format!("Key ID {key_id}")),
                    ))
                }
                "gateway_console_link" => {
                    let p = require_cli(true)?;
                    live("opening Antseed Card checkout console link")?;
                    let url = fetch_antseed_console_link(&p)?;
                    Ok(AntseedActionOutcome {
                        console_url: Some(url),
                        ..outcome(
                            "Prepared owner-only Antseed Console link (Wallet & Funding → Add funds → Card)."
                                .into(),
                        )
                    })
                }
                "x402_topup" => {
                    let raw_amt = req
                        .amount_usdc
                        .as_deref()
                        .ok_or("Enter a USDC top-up amount between $2 and $500.")?;
                    let (_, clean_amt) = parse_antseed_topup_usd(raw_amt)?;
                    let key = gw_key()?
                        .ok_or("Create a Cloak Antseed Gateway key (--allow-topup) first.")?;
                    let (payer_id, payer_addr, _) = resolve_base_x402_wallet_readonly(
                        req.payer_wallet_kind.as_deref(),
                        &dir,
                        ro_dir.as_deref(),
                    )?;
                    const PAYER_CHANGED: &str =
                        "The Base payer changed. Refresh and approve the top-up again.";
                    if req.expected_payer.as_deref() != Some(payer_addr.as_str()) {
                        return Err(PAYER_CHANGED.into());
                    }
                    live("signing Base USDC x402 top-up")?;
                    let expected_pay_to = req
                        .payout_wallet
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    // The unpaid challenge can outlive the selected wallet or this session.
                    let current_signer = || {
                        let (_, k) =
                            load_provider_wallet_readonly(payer_id, &dir, ro_dir.as_deref())?
                                .filter(|(addr, _)| addr.eq_ignore_ascii_case(&payer_addr))
                                .ok_or(PAYER_CHANGED)?;
                        live("signing Base USDC x402 top-up")?;
                        Ok(k)
                    };
                    let res = rt.block_on(execute_antseed_x402_topup(
                        &dir,
                        &key,
                        &payer_addr,
                        current_signer,
                        &clean_amt,
                        expected_pay_to,
                    ))?;
                    map_x402_topup_outcome(act, res, Some(payer_id))
                }
                "x402_resume_pending" => {
                    let key = gw_key()?.ok_or("Cloak Antseed Gateway key is missing.")?;
                    live("checking pending x402 top-up")?;
                    let res = rt.block_on(resume_pending_antseed_x402_topup(&dir, &key))?;
                    map_x402_topup_outcome(act, res, None)
                }
                "buyer_start" => {
                    let p = require_cli(true)?;
                    if req.require_verifier {
                        let v = am::inspect_antseed_verifier_drift(Some(&p), &home);
                        if v.status != "aligned" {
                            return Err(v.detail.unwrap_or_else(|| {
                                concat!(
                                    "Prepare the pinned @antseed/antseed-verifier before starting ",
                                    "with --require-verifier."
                                )
                                .into()
                            }));
                        }
                    }
                    self.start_antseed_slot(scope, "starting Antseed buyer", |s| {
                        s.start_buyer(&p, req.require_verifier)
                    })?;
                    Ok(outcome(if req.require_verifier {
                        "Started Antseed buyer with --require-verifier on 127.0.0.1:8377.".into()
                    } else {
                        "Started Antseed buyer on 127.0.0.1:8377.".into()
                    }))
                }
                "seller_start" => {
                    let p = require_cli(true)?;
                    self.start_antseed_slot(scope, "starting Antseed seller", |s| {
                        let logs = Arc::clone(&s.logs);
                        s.seller.start(&p, &["seller", "start"], logs)?;
                        s.last_error = None;
                        Ok(())
                    })?;
                    Ok(outcome("Started Antseed direct P2P seller.".into()))
                }
                "colony_start_paid" | "colony_start" => {
                    let inner = Arc::clone(&self.inner);
                    let (sup, colony) = self.antseed_slot();
                    let snap = colony.start(
                        &rt,
                        self.platform_capabilities().os,
                        None,
                        move |bytes| {
                            let g = inner.lock().expect("service lock");
                            Self::check_posture_inner(&g, scope, "Colony started")?;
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
                                    format!(
                                        "MemoryGovernor denied Colony serving lease: {}",
                                        d.reason
                                    )
                                })
                        },
                        self.release_colony_lease_cb(),
                    )?;
                    sup.lock().expect("antseed sup lock").last_error = None;
                    Ok(outcome(format!(
                        "Started built-in Colony worker ({}) with MemoryGovernor work lease.",
                        snap.plan.service
                    )))
                }
                "colony_resume" => {
                    live("resuming Colony worker")?;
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
                    let code = self.antseed_slot().1.sign_payout_link_code(&rt, w)?;
                    Ok(AntseedActionOutcome {
                        payout_code: Some(code),
                        ..outcome_detail(
                            "Signed antseed-link payout code for verified pool contract.".into(),
                            Some(format!("Payout wallet {w}")),
                        )
                    })
                }
                _ => {
                    let owned_args =
                        resolve_antseed_cli_action_args(act, req.amount_usdc.as_deref())?;
                    let refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
                    let p = require_cli(false)?;
                    let out = run_antseed_cli_bounded(&p, &refs, CLI_CMD_TIMEOUT_SECS)?;
                    Ok(outcome_detail(
                        format!("Executed `antseed {}` with owner approval.", refs.join(" ")),
                        (!out.is_empty()).then_some(out),
                    ))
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
}

#[cfg(feature = "pack-p2p-serving")]
pub(crate) use enabled::AntseedRuntimeSlot;
